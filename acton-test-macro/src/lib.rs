/*
 * Copyright (c) 2024. Govcraft
 *
 * Licensed under either of
 *   * Apache License, Version 2.0 (the "License");
 *     you may not use this file except in compliance with the License.
 *     You may obtain a copy of the License at http://www.apache.org/licenses/LICENSE-2.0
 *   * MIT license: http://opensource.org/licenses/MIT
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the applicable License for the specific language governing permissions and
 * limitations under that License.
 */

use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, ItemFn, LitInt, LitStr};

/// Runs an asynchronous test on a private Acton runtime.
///
/// The default is two workers. Select `flavor = "current_thread"` for a
/// single driver or `worker_threads = N` for a custom pool. Tests which
/// intentionally catch panics may specify `allow_panics`. A panic escaping
/// the test itself always reaches the test harness.
#[proc_macro_attribute]
pub fn acton_test(attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut input = parse_macro_input!(item as ItemFn);
    if input.sig.asyncness.take().is_none() {
        return syn::Error::new_spanned(input.sig, "acton_test requires an async function")
            .into_compile_error()
            .into();
    }
    let mut allow_panics = false;
    let mut current = None;
    let mut workers = None;
    let parser = syn::meta::parser(|meta| {
        if meta.path.is_ident("allow_panics") && !allow_panics {
            allow_panics = true;
        } else if meta.path.is_ident("flavor") && current.is_none() {
            let flavor = meta.value()?.parse::<LitStr>()?;
            current = Some(match flavor.value().as_str() {
                "multi_thread" => false,
                "current_thread" => true,
                _ => return Err(meta.error("expected multi_thread or current_thread")),
            });
        } else if meta.path.is_ident("worker_threads") && workers.is_none() {
            let count = meta.value()?.parse::<LitInt>()?.base10_parse::<usize>()?;
            if count == 0 {
                return Err(meta.error("worker_threads must be greater than zero"));
            }
            workers = Some(count);
        } else {
            return Err(meta.error("unknown or duplicate acton_test option"));
        }
        Ok(())
    });
    parse_macro_input!(attr with parser);
    let builder = if current == Some(true) {
        if workers.is_some() {
            return syn::Error::new_spanned(input.sig, "current_thread cannot use worker_threads")
                .into_compile_error()
                .into();
        }
        quote!(::acton_test::runtime::Builder::new_current_thread())
    } else {
        let workers = workers.unwrap_or(2);
        quote!(::acton_test::runtime::Builder::new_multi_thread().worker_threads(#workers))
    };
    let name = &input.sig.ident;
    let body = input.block;
    input.block = syn::parse_quote!({
        ::acton_test::support::run(stringify!(#name), #builder, #allow_panics, async move #body)
    });
    quote!(#[test] #input).into()
}
