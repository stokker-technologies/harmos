# Allow Remote Access

Let other computers use your application, with encryption and one credential per device. A user pairs a device once and can
revoke it later.

Before this, [put operations on a gRPC service](serve-clients.md).

## 1. Keep the Credentials

Harmos creates the certificate, its private key and the list of paired devices. Where they are kept is up to you: a file that only
your user can read, or the key store of the operating system. Implement two methods:

```rust
use harmos::grpc::access::{CredentialStore, Credentials, Pending};

impl CredentialStore for KeyStore {
    fn load(&self) -> Pending<'_, Option<Credentials>> {
        Box::pin(async move { self.read().await })
    }

    fn commit(&self, expected_revision: u64, value: Credentials) -> Pending<'_, ()> {
        Box::pin(async move { self.replace(expected_revision, value).await })
    }
}
```

`commit` replaces everything or nothing. It must refuse if the stored revision is not the expected one; 0 means that nothing is
stored yet.

## 2. Turn It On

```rust
use harmos::grpc::Settings;
use harmos::grpc::access::AccessSettings;
use harmos_protocol::host::access::ListenerValue;

runtime.grpc().configure_access(
    AccessSettings {
        listener: ListenerValue {
            enabled: true,
            endpoint: "0.0.0.0:50443".into(),
            certificate_names: vec!["bench.local".into()],
        },
        transport: Settings::default(),
        handshake_timeout: Duration::from_secs(5),
        pairings: count(8),
        label_bytes: count(128),
    },
    Arc::new(key_store),
).await?;
```

`certificate_names` are the names and addresses under which clients reach this computer. The `listener` value is only the first
one: from then on the stored value counts, and users can change it.

## 3. Pair a Device

```rust
use harmos_operations::host::declarations::access::PairingsCreate;
use harmos_protocol::host::access::PairingsCreateRequest;

let pairing = runtime.operations
    .call_native::<PairingsCreate>(PairingsCreateRequest { label: "Alice's laptop".into() })
    .await?;
```

The answer has everything the device needs:

| Field | What it is |
| --- | --- |
| `endpoint` | Where to connect |
| `pinned_certificate_pem` | The certificate to trust, and no other |
| `credential` | The secret, sent as `authorization: Bearer <credential>` |

The secret is shown this once. Harmos keeps only its hash, so a lost one is replaced by pairing again.

## 4. Manage Access

These operations sit next to `PairingsCreate`:

| Operation | What it does |
| --- | --- |
| `PairingsList`, `PairingsDelete` | Show the devices, or revoke one |
| `ListenerGet`, `ListenerSet` | Read or change the address and names, or switch access off |
| `CertificatesCreate` | Makes a new certificate and revokes every device |

Changing the certificate names makes a new certificate too. Open connections survive, but every device must be paired again.

These operations are not on the network by themselves. Offer them in your own interface, for example on a second server that
listens on this computer only. Then a user who locked everybody out can still get back in.

## Know Who Is Calling

An accepted call carries `harmos::grpc::access::Principal` with the `pairing_id`. A
[middleware](serve-clients.md#check-who-is-calling) can read it and decide what this device may do.

## Use Your Own Certificate

If you have one from a certificate authority, skip pairing and attach the server with it:

```rust
let certificate = ServerCertificate::from_pem(&certificate_pem, &private_key_pem)?;
runtime.grpc().attach_with_certificate(settings, certificate.clone(), Duration::from_secs(5)).await?;
```

`certificate.reload(..)` swaps in a renewed one without a restart. An invalid one is refused and the old one stays.
