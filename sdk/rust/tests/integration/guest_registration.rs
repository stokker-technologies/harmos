/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Inspect Guest Builder Values

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use harmos::sdk::plugin::{Context, Operation, Plugin};
use harmos::sdk::{
    Result,
    wasm::{Initialize, Registration},
};

// Standard Library Imports

// Third Party Imports

// Local Imports
use harmos_protocol::model::Visibility;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[test]
fn guest_registration_describes_values_before_initialization() {
    // Compose the Same Unary Builder Used by Native Plugins
    let plugin = Plugin::new("guest", "1.0.0", |ctx| {
        ctx.register(Operation::new("guest.echo", Visibility::Protected, async |_: &Context, _: ()| -> Result<()> {
            panic!("inspection entered a handler")
        }))?;
        Ok(())
    })
    .expect("Register Plugin Declarations");
    let registration = Registration {
        on_cleanup: vec![Box::new(|| panic!("inspection entered cleanup"))],
        capacity: 2,
        on_initialize: Some(Initialize::new(async |_: &Context, _: Vec<u8>| panic!("inspection initialized a plugin"))),
        ..Registration::new(plugin)
    };

    // Read the Authoritative Declarations Without Entering Authored Code
    let metadata = registration.metadata().unwrap();
    let declarations = metadata.declarations.unwrap();
    assert_eq!(declarations.operations[0].id, "guest.echo");
    assert_eq!(declarations.operations[0].fingerprint.len(), 32);
    assert_eq!(declarations.digest, harmos_protocol::schema::declarations_digest(&declarations));

    // Refuse Invalid Builder Values Before Creating an Adapter
    assert!(
        Registration {
            capacity: 0,
            ..Registration::new(Plugin::new("fixture", "1.0.0", |_| Ok(())).unwrap())
        }
        .metadata()
        .is_err()
    );
    assert!(Registration::new(Plugin::new("invalid owner", "1.0.0", |_| Ok(())).unwrap()).metadata().is_err());

    // A Plugin That Replaces the Registered One Still Serves Files, Which a Guest Cannot
    let [first, second] = ["first", "second"].map(|id| Plugin::new(id, "1.0.0", |_| Ok(())).unwrap());
    assert!(
        Registration {
            plugin: second,
            ..Registration::new(first)
        }
        .metadata()
        .unwrap_err()
        .to_string()
        .contains("Registration::new")
    );
}
