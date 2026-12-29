# Add Settings

Let a user adjust a plugin without touching its code. The plugin declares its settings; the host keeps the values, checks
them and hands them back.

This page continues the thermometer from [Write Your First Plugin](../../tutorials/first-plugin.md) and gives it an offset for
calibration.

## 1. Declare the Setting

Give each setting a name, a title, a description and a default. The type of the default is the type of the setting.

```rust
let settings = SettingsDeclarations {
    values: vec![SettingDeclaration {
        name: "offset".into(),
        title: "Offset".into(),
        description: "Added to every reading, in °C".into(),
        default: Some(SettingValue { value: Some(setting_value::Value::Number(0.5)) }),
        ..Default::default()
    }],
};
```

```python
offset = SettingDeclaration(
    name="offset",
    title="Offset",
    description="Added to every reading, in °C",
    default=SettingValue(number=0.5),
)
```

```csharp
var offset = new SettingValue { Number = 0.5 };
```

```cpp
harmos::SettingDeclaration offset;
offset.set_name("offset");
offset.set_title("Offset");
offset.set_description("Added to every reading, in °C");
offset.mutable_default_()->set_number(0.5);
```

A setting is a flag, an integer, a number, a text or a duration. `minimum`, `maximum` and `choices` limit what may be saved.

## 2. Register It

A plugin also says which host operations it calls, so that a host without them refuses it at the start. Reading its settings is
one of them:

```rust
let plugin = Plugin::new("thermometer", "0.1.0", |ctx| {
    ctx.register(settings)?;
    ctx.register(HostOperation::PluginsSettingsList)?;
    ctx.register(readings)?;
    ctx.register(sampler)
})?;
```

```python
catalog = Catalog(Thermometer(), requires=[HostOperation.PLUGINS_SETTINGS_LIST], settings=[offset])
```

```csharp
var plugin = new Plugin("thermometer", "0.1.0", ctx =>
{
  ctx.Register("offset", offset, "Offset", "Added to every reading, in °C");
  ctx.Register(HostOperation.PluginsSettingsList);
});
```

```cpp
Plugin plugin("thermometer", "0.1.0", [&](Registrar &ctx) {
  ctx.add(offset);
  ctx.add(HostOperation::PluginsSettingsList);
  ctx.add(readings);
  ctx.add(sampler);
});
```

## 3. Read It

In an operation or an observer:

```rust
async fn read(context: &Context) -> Result<Reading> {
    let settings = context.settings().list().await?.value.unwrap_or_default();
    match settings.values.get("offset").and_then(|setting| setting.value.as_ref()) {
        Some(setting_value::Value::Number(offset)) => Ok(Reading { celsius: 20.0 + offset }),
        _ => Err(Error::Invalid("the offset must be a number".into())),
    }
}
```

```python
@observer("thermometer.reading", row=DoubleValue, interval=Duration(nanos=100_000_000))
async def read(self, context: Context) -> DoubleValue:
    settings = await context.settings()
    return DoubleValue(value=20.0 + settings.value.values["offset"].number)
```

```csharp
ctx.Register<DoubleValue>("thermometer.reading", interval, async context =>
{
  var settings = await context.Host.Plugins.Settings.List();
  return new DoubleValue { Value = 20.0 + settings.Value.Values["offset"].Number };
});
```

```cpp
[](Context &context) {
  const auto settings = context.settings();
  DoubleValue celsius;
  celsius.set_value(20.0 + settings.value().values().at("offset").number());
  return celsius;
}
```

The answer always holds every setting, with the default where the user chose nothing. A plugin sees only its own settings.

The plugin is not told when a value changes, so read it when you need it.

## 4. Run It Under a Plugin Manager

The values belong to an installed plugin, so the host needs a [plugin manager](../host/manage-plugins.md). A plugin that
the host starts directly with `attach_grpc` has none. If it asks for its settings, it never becomes ready.

## Secrets

Settings are kept and shown as they are. Do not put a password or a token in one; let the application hand it over in an
operation of its own.
