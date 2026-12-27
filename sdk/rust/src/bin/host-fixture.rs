/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Managed Host Lifecycle Fixture

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use harmos::sdk::plugin::{Context, Operation, Plugin};
use harmos::sdk::{Message, Result, Visibility};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Message)]
struct Input {
    value: Vec<u8>,
}

#[derive(Message)]
struct Output {
    value: Vec<u8>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn main() -> Result<()> {
    let cleanup = std::env::args().nth(1).expect("Cleanup Evidence Path");
    let plugin = Plugin {
        on_stop: vec![Box::new(move || {
            std::fs::write(&cleanup, b"stopped")?;
            Ok(())
        })],
        ..Plugin::new("placement", "1.0.0", |ctx| {
            ctx.register(Operation::new("placement.echo", Visibility::Protected, echo))?;
            ctx.register(Operation::new("placement.environment", Visibility::Protected, environment))?;
            Ok(())
        })
        .expect("Register Plugin Declarations")
    };
    plugin.run()
}

async fn echo(_: &Context, input: Input) -> Result<Output> {
    Ok(Output { value: input.value })
}

async fn environment(_: &Context, input: Input) -> Result<Output> {
    let name = String::from_utf8(input.value).expect("Environment Variable Name Is UTF-8");
    let value = std::env::var(name).expect("Requested Environment Variable Exists");
    Ok(Output { value: value.into_bytes() })
}

/* === Tests === */
