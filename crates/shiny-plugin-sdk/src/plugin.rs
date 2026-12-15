//! The `Plugin` trait.
//!
//! Plugins are compiled as `cdylib` and loaded with `libloading`. The export
//! symbol is `shiny_plugin_entry`; it returns a heap-allocated `*mut dyn Plugin`
//! that the loader takes ownership of.

use std::sync::Arc;
use async_trait::async_trait;

use crate::manifest::Manifest;
use crate::tools::RegistryBuilder;
use crate::services::PluginCtx;

pub const PLUGIN_ENTRY_SYMBOL: &str = "shiny_plugin_entry";

/// The symbol an in-process plugin exports with its [`PLUGIN_ABI`]; the
/// loader compares it with its own before calling `shiny_plugin_entry`.
pub const PLUGIN_ABI_SYMBOL: &str = "shiny_plugin_abi";

/// Fingerprint of this SDK's source, the workspace's dependency versions and
/// the compiler (see `build.rs`). Host and cdylib plugin must agree on it:
/// Rust lays out the types crossing `dlopen` from exactly these inputs.
pub const PLUGIN_ABI: &str = env!("SHINY_PLUGIN_ABI");

/// Signature of [`PLUGIN_ABI_SYMBOL`]: a NUL-terminated ASCII fingerprint.
pub type PluginAbiFn = extern "C" fn() -> *const u8;

/// [`PLUGIN_ABI`] with a trailing NUL, for [`PLUGIN_ABI_SYMBOL`].
pub fn plugin_abi_cstr() -> &'static [u8] {
    concat!(env!("SHINY_PLUGIN_ABI"), "\0").as_bytes()
}

/// Export [`PLUGIN_ABI_SYMBOL`] from a cdylib plugin. `ctx_plugin!` does it;
/// a plugin with a hand-written `shiny_plugin_entry` calls this beside it.
#[macro_export]
macro_rules! export_plugin_abi {
    () => {
        #[no_mangle]
        pub extern "C" fn shiny_plugin_abi() -> *const u8 {
            $crate::plugin::plugin_abi_cstr().as_ptr()
        }
    };
}

/// The trait every plugin implements.
#[async_trait]
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> &Manifest;

    /// Populate `builder` with tools, routes, crons, skills markdown, and
    /// persona fragment. The installer calls this once after `dlopen`.
    fn register(&self, ctx: Arc<PluginCtx>, builder: &mut RegistryBuilder<'_>);

    /// Called once after registration — gives the plugin a chance to start
    /// background services (gpsd, cron loops, etc.) and stash any state.
    /// Default impl is a no-op.
    async fn on_load(&self, _ctx: Arc<PluginCtx>) {}

    /// Called on plugin uninstall — gives the plugin a chance to flush
    /// background state. Default no-op.
    async fn on_unload(&self, _ctx: Arc<PluginCtx>) {}

    /// Optional hook fired when a new user registers in core identity.
    /// Plugins can use this to provision a profile row. Default no-op.
    async fn on_user_registered(&self, _ctx: Arc<PluginCtx>, _user_id: &str) {}

    /// Resolve a `handler_tag` (declared via `builder.route(..)` in `register`)
    /// to its handler. Called by the installer when building the live router.
    /// Default: no routes. Override to serve `RouteSpec`s.
    fn route_handler(&self, _tag: &str) -> Option<crate::routes::RouteHandler> {
        None
    }
}

/// C entry symbol shape. The loader transmutes the loaded symbol pointer to
/// this function type and calls it.
pub type PluginEntry = unsafe extern "C" fn() -> *mut dyn Plugin;