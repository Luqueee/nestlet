//! The language-neutral half of the generator: reading the API description (descriptors and
//! `nestlet.*` options), the names and documentation every language derives its output from,
//! the plugin parameter and the contract a language implements.

mod context;
pub mod model;
mod names;
mod params;

pub(crate) use context::{Context, Docs, homes, stem};
pub(crate) use names::{camel, field_opts, upper_snake};
pub use params::Params;

use prost_reflect::DescriptorPool;

/// A generated file: its path below the output directory and its content.
pub type Output = (String, String);

/// A target language. `render` writes the files `params` selects for each proto file in `files`;
/// the files of one language share a naming scheme (`<stem>_<part>.<ext>`).
pub trait Language: Sync {
    /// The value of the `lang=` parameter that selects this language.
    fn name(&self) -> &'static str;

    fn render(
        &self,
        pool: &DescriptorPool,
        files: &[String],
        params: &Params,
    ) -> Result<Vec<Output>, String>;
}
