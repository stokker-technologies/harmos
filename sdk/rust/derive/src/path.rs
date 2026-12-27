/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use proc_macro2::TokenStream;
use quote::ToTokens;
use syn::spanned::Spanned;
use syn::{Error, Meta, Path};
// Local Imports

/* === Constants === */

pub(crate) const KEY: &str = "harmos_path";

/// Crates That Export the Framework at Their Root, Most Complete First. `harmos` Does Once Its Runtime Is On;
/// Without It, the Crate Holds Only `harmos::sdk`.
#[cfg(feature = "runtime")]
const PACKAGES: [&str; 4] = ["harmos-runtime", "harmos", "harmos-operations", "harmos-domain"];
#[cfg(not(feature = "runtime"))]
const PACKAGES: [&str; 3] = ["harmos-runtime", "harmos-operations", "harmos-domain"];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(crate) struct HarmosPath(Path);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl HarmosPath {
    pub(crate) fn catalog() -> Self {
        for package in PACKAGES {
            let Ok(found) = proc_macro_crate::crate_name(package) else {
                continue;
            };
            let name = match found {
                proc_macro_crate::FoundCrate::Itself => package.replace('-', "_"),
                proc_macro_crate::FoundCrate::Name(name) => name,
            };
            let name = syn::Ident::new(&name, proc_macro2::Span::call_site());
            return Self(syn::parse_quote!(::#name));
        }
        Self(syn::parse_quote!(::harmos))
    }

    pub(crate) fn resolve(explicit: Option<Path>) -> Self {
        explicit.map(Self).unwrap_or_else(Self::catalog)
    }
}

impl ToTokens for HarmosPath {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        self.0.to_tokens(tokens);
    }
}

/* === Public Functions === */

pub(crate) fn declared(meta: &Meta) -> Option<Result<Path, Error>> {
    let Meta::NameValue(named) = meta else {
        return None;
    };
    if !named.path.is_ident(KEY) {
        return None;
    }

    Some(syn::parse2::<Path>(named.value.to_token_stream()).map_err(|error| {
        Error::new(named.value.span(), format!("`{KEY}` names the crate path generated code resolves harmos through: {error}"))
    }))
}

/* === Private Functions === */

/* === Tests === */
