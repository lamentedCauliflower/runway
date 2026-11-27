//! The catalogue's view of a Source: its name, its listings, and how one
//! listing page becomes Image Collection descriptors and further pages.

use anyhow::Result;
use runway_storage::ImageCollectionDescriptor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub key: &'static str,
    pub first_page_url: String,
}

#[derive(Debug, Default)]
pub struct ListingPage {
    pub image_collections: Vec<ImageCollectionDescriptor>,
    pub further_pages: Vec<String>,
}

#[allow(async_fn_in_trait)] // one generic Discovery holds the future, never a dyn Source
pub trait Source {
    fn name(&self) -> &'static str;

    fn listings(&self) -> Vec<Listing>;

    /// Which listing a page URL belongs to, so its walk can be completed.
    fn listing_of(&self, url: &str) -> Option<&'static str>;

    fn parse_listing(&self, url: &str, body: &str) -> Result<ListingPage>;

    async fn fetch(&self, url: &str) -> Result<String>;
}
