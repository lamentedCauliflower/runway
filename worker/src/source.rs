//! The catalogue's view of a Source: its name, its listings, and how one
//! listing page becomes Image Collection descriptors and further pages.

use std::future::Future;

use anyhow::Result;
use runway_storage::{ImageCollectionDescriptor, ImageDescriptor};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCollectionPage {
    pub reported_count: i32,
    /// In page order: an Image's position is its index.
    pub images: Vec<ImageDescriptor>,
}

#[allow(async_fn_in_trait)] // one generic Discovery holds the future, never a dyn Source
pub trait Source {
    fn name(&self) -> &'static str;

    fn listings(&self) -> Vec<Listing>;

    /// Which listing a page URL belongs to, so its walk can be completed.
    fn listing_of(&self, url: &str) -> Option<&'static str>;

    fn parse_listing(&self, url: &str, body: &str) -> Result<ListingPage>;

    /// The page to read an Image Collection from, asking for all its Images.
    fn image_collection_page_url(&self, image_collection_url: &str) -> String;

    fn parse_image_collection(&self, url: &str, body: &str) -> Result<ImageCollectionPage>;

    /// Send, so a Source's tasks can run concurrently.
    fn fetch(&self, url: &str) -> impl Future<Output = Result<String>> + Send;

    fn fetch_bytes(&self, url: &str) -> impl Future<Output = Result<Vec<u8>>> + Send;
}
