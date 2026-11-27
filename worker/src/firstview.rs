//! firstVIEW's listing pages, mapped into the catalogue's terms.
//!
//! The structure and the field values are in `docs/research/firstview.md`.

use std::time::Duration;

use anyhow::{Context, Result};
use runway_storage::{
    Category, Gender, ImageCollectionDescriptor, ImageCollectionKind, ImageDescriptor, Season,
    SeasonTerm,
};
use scraper::{ElementRef, Html, Selector};

use crate::source::{ImageCollectionPage, Listing, ListingPage, Source};

pub const NAME: &str = "firstview";
const LISTINGS: [&str; 2] = ["women", "men"];

pub struct FirstView {
    base_url: String,
    client: reqwest::Client,
}

impl FirstView {
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            // No fixed rate: ADR 0004. The timeout is a request budget, not a
            // politeness setting.
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("the HTTP client builds"),
        }
    }

    fn page_url(&self, listing: &'static str, page: u32) -> String {
        let gender = match listing {
            "women" => "Women",
            "men" => "Men",
            other => panic!("firstVIEW has no {other} listing"),
        };
        format!(
            "{}/collection_results.php?page={page}&filter_year=&filter_season=&s_t=&s_p=&s_g={gender}&s_n=&l=",
            self.base_url
        )
    }

    fn row(
        &self,
        title: &ElementRef<'_>,
        info: &ElementRef<'_>,
    ) -> Option<ImageCollectionDescriptor> {
        let href = title.select(&selector("a")).next()?.value().attr("href")?;
        let source_ref = href.split_once("id=")?.1.split('&').next()?.to_string();
        let designer_name = title
            .select(&selector("strong"))
            .next()
            .map(|strong| strong.text().collect::<String>())?;
        let season_text = text_of(title.select(&selector("span.seasonX")).next())?;
        let gender_text = text_of(title.select(&selector("span.gender")).next())?;
        let nature = text_of(info.select(&selector("span.nature")).next()).unwrap_or_default();
        let type_text = text_of(info.select(&selector("span.type")).next()).unwrap_or_default();

        let Some(season) = season(&season_text) else {
            tracing::warn!(
                designer = %designer_name,
                season = %season_text,
                "skipping a listing row whose Season the catalogue cannot map yet"
            );
            return None;
        };
        let Some(kind) = kind(&type_text) else {
            tracing::warn!(
                designer = %designer_name,
                kind = %type_text,
                "skipping a listing row whose type the catalogue cannot map yet"
            );
            return None;
        };
        let Some(category) = category(&nature) else {
            tracing::warn!(
                designer = %designer_name,
                nature = %nature,
                "skipping a listing row whose nature the catalogue cannot map yet"
            );
            return None;
        };
        let Some(gender) = gender(&gender_text) else {
            tracing::warn!(
                designer = %designer_name,
                gender = %gender_text,
                "skipping a listing row whose Gender the catalogue cannot map"
            );
            return None;
        };

        Some(ImageCollectionDescriptor {
            designer_name,
            season,
            category,
            gender,
            kind,
            source_ref: source_ref.clone(),
            source_url: format!("{}/collection_images.php?id={source_ref}", self.base_url),
        })
    }

    /// `/files/N/thumb_<imageid>-<hash>.jpg` gives the id and, without the
    /// `thumb_`, the full image's URL.
    fn image(&self, src: &str) -> Option<ImageDescriptor> {
        let filename = src.rsplit('/').next()?;
        let source_ref = filename
            .strip_prefix("thumb_")?
            .split('-')
            .next()?
            .to_string();
        let full_path = src.replace("/thumb_", "/");
        let source_url = if full_path.starts_with("http") {
            full_path
        } else if full_path.starts_with('/') {
            format!("{}{full_path}", self.base_url)
        } else {
            format!("{}/{full_path}", self.base_url)
        };
        Some(ImageDescriptor {
            source_ref,
            source_url,
        })
    }
}

impl Source for FirstView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn listings(&self) -> Vec<Listing> {
        LISTINGS
            .into_iter()
            .map(|key| Listing {
                key,
                first_page_url: self.page_url(key, 0),
            })
            .collect()
    }

    fn listing_of(&self, url: &str) -> Option<&'static str> {
        if url.contains("s_g=Women") {
            Some("women")
        } else if url.contains("s_g=Men") {
            Some("men")
        } else {
            None
        }
    }

    fn parse_listing(&self, url: &str, body: &str) -> Result<ListingPage> {
        let document = Html::parse_document(body);
        let results = document
            .select(&selector("#cd_results"))
            .next()
            .context("no #cd_results in the listing page")?;
        let (result_count, page_count) = parse_counts(&results.text().collect::<String>())?;

        let image_collections = if result_count == 0 {
            Vec::new()
        } else {
            let titles = document
                .select(&selector("h3.collectTitle"))
                .collect::<Vec<_>>();
            let infos = document
                .select(&selector("p.collecInfo"))
                .collect::<Vec<_>>();
            titles
                .iter()
                .zip(&infos)
                .filter_map(|(title, info)| self.row(title, info))
                .collect()
        };

        // Page 0 is the only page whose count tells us the rest of the walk.
        // Re-enqueuing from every page would re-open pages already done.
        let page = page_parameter(url).unwrap_or(0);
        let further_pages = if page == 0 && result_count > 0 {
            (1..page_count)
                .map(|page| replace_page_parameter(url, page))
                .collect()
        } else {
            Vec::new()
        };

        Ok(ListingPage {
            image_collections,
            further_pages,
        })
    }

    fn image_collection_page_url(&self, image_collection_url: &str) -> String {
        format!("{image_collection_url}&list=all")
    }

    fn parse_image_collection(&self, _url: &str, body: &str) -> Result<ImageCollectionPage> {
        let document = Html::parse_document(body);
        let info = document
            .select(&selector("span.info"))
            .next()
            .context("no span.info in the Image Collection page")?;
        let reported_count = info
            .text()
            .collect::<String>()
            .split_whitespace()
            .next()
            .and_then(|count| count.parse::<i32>().ok())
            .context("no picture count in span.info")?;

        let images = document
            .select(&selector("img[src*='/thumb_']"))
            .filter_map(|image| self.image(image.value().attr("src")?))
            .collect();

        Ok(ImageCollectionPage {
            reported_count,
            images,
        })
    }

    async fn fetch(&self, url: &str) -> Result<String> {
        String::from_utf8(self.fetch_bytes(url).await?)
            .with_context(|| format!("reading {url} as text"))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .with_context(|| format!("fetching {url}"))?
            .error_for_status()
            .with_context(|| format!("fetching {url}"))?;
        let bytes = response
            .bytes()
            .await
            .with_context(|| format!("reading the body of {url}"))?;
        Ok(bytes.to_vec())
    }
}

fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("a static selector is valid")
}

fn text_of(element: Option<ElementRef<'_>>) -> Option<String> {
    element.map(|element| element.text().collect::<String>().trim().to_string())
}

/// `49252 results - 2463 page(s)`. A page with no number in it failed softly;
/// it is never an empty listing, which says `0 results - 0 page(s)`.
fn parse_counts(text: &str) -> Result<(u64, u32)> {
    let mut fields = text.split_whitespace();
    let result_count = fields
        .next()
        .and_then(|field| field.parse::<u64>().ok())
        .context("no result count in #cd_results")?;
    let page_count = fields
        .nth(2)
        .and_then(|field| field.parse::<u32>().ok())
        .context("no page count in #cd_results")?;
    Ok((result_count, page_count))
}

fn season(text: &str) -> Option<Season> {
    let mut parts = text.split_whitespace().collect::<Vec<_>>();
    let year = parts.pop()?.parse::<i16>().ok()?;
    if !(1900..=2100).contains(&year) {
        return None;
    }
    let term = match parts.join(" ").replace(" / ", "/").as_str() {
        "" => SeasonTerm::YearOnly,
        "Spring/Summer" => SeasonTerm::SpringSummer,
        "Fall/Winter" => SeasonTerm::FallWinter,
        "Prefall" => SeasonTerm::Prefall,
        "Cruise" => SeasonTerm::Cruise,
        _ => return None,
    };
    Some(Season { year, term })
}

fn kind(text: &str) -> Option<ImageCollectionKind> {
    match text {
        "Runway Collection" => Some(ImageCollectionKind::Runway),
        "Runway Details" => Some(ImageCollectionKind::Details),
        "Runway Atmosphere" => Some(ImageCollectionKind::Atmosphere),
        "Backstage Beauty and Fashion" => Some(ImageCollectionKind::Backstage),
        "Lookbook" => Some(ImageCollectionKind::Lookbook),
        _ => None,
    }
}

fn category(text: &str) -> Option<Category> {
    match text {
        "Ready-to-Wear" => Some(Category::ReadyToWear),
        "Haute Couture" => Some(Category::HauteCouture),
        "Swim" => Some(Category::Swim),
        _ => None,
    }
}

fn gender(text: &str) -> Option<Gender> {
    match text {
        "Women" => Some(Gender::Women),
        "Men" => Some(Gender::Men),
        _ => None,
    }
}

fn page_parameter(url: &str) -> Option<u32> {
    url.split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix("page=")?.parse().ok())
}

fn replace_page_parameter(url: &str, page: u32) -> String {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let query = query
        .split('&')
        .map(|pair| {
            if pair.starts_with("page=") {
                format!("page={page}")
            } else {
                pair.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("&");
    format!("{path}?{query}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const WOMEN_0: &str = include_str!("../tests/fixtures/firstview/women-0.html");
    const WOMEN_1: &str = include_str!("../tests/fixtures/firstview/women-1.html");
    const MEN_0: &str = include_str!("../tests/fixtures/firstview/men-0.html");
    const NO_COUNT: &str = include_str!("../tests/fixtures/firstview/no_count.html");
    const EMPTY: &str = include_str!("../tests/fixtures/firstview/empty.html");
    const BRIDAL: &str = include_str!("../tests/fixtures/firstview/bridal.html");
    const COLLECTION_58096: &str =
        include_str!("../tests/fixtures/firstview/collection-58096.html");
    const COLLECTION_58097: &str =
        include_str!("../tests/fixtures/firstview/collection-58097.html");

    fn firstview() -> FirstView {
        FirstView::new("https://fake.test")
    }

    fn url(listing: &'static str, page: u32) -> String {
        firstview().page_url(listing, page)
    }

    fn refs(page: &ListingPage) -> Vec<&str> {
        page.image_collections
            .iter()
            .map(|descriptor| descriptor.source_ref.as_str())
            .collect()
    }

    #[test]
    fn parses_the_rows_and_the_page_count_of_page_0() {
        let page = firstview()
            .parse_listing(&url("women", 0), WOMEN_0)
            .expect("the listing parses");

        assert_eq!(refs(&page), ["58096", "2063", "58106", "3421", "4102"]);
        assert_eq!(
            page.further_pages,
            [url("women", 1)],
            "one page count means pages 1 to M-1"
        );

        let chanel = &page.image_collections[0];
        assert_eq!(
            chanel.designer_name, " CHANEL ",
            "the name as firstVIEW wrote it"
        );
        assert_eq!(
            chanel.season,
            Season {
                year: 2027,
                term: SeasonTerm::SpringSummer
            }
        );
        assert_eq!(
            (chanel.category, chanel.gender, chanel.kind),
            (
                Category::ReadyToWear,
                Gender::Women,
                ImageCollectionKind::Runway
            )
        );
        assert_eq!(
            chanel.source_url,
            "https://fake.test/collection_images.php?id=58096"
        );

        let year_only = &page.image_collections[1];
        assert_eq!(
            year_only.season,
            Season {
                year: 2011,
                term: SeasonTerm::YearOnly
            }
        );

        let kinds = page
            .image_collections
            .iter()
            .map(|descriptor| descriptor.kind)
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                ImageCollectionKind::Runway,
                ImageCollectionKind::Runway,
                ImageCollectionKind::Backstage,
                ImageCollectionKind::Atmosphere,
                ImageCollectionKind::Lookbook,
            ]
        );
    }

    #[test]
    fn parses_later_pages_without_enqueuing_more_pages() {
        let page = firstview()
            .parse_listing(&url("women", 1), WOMEN_1)
            .expect("the listing parses");

        assert_eq!(refs(&page), ["58097", "3001", "54773", "57934"]);
        assert!(page.further_pages.is_empty());
        assert_eq!(
            page.image_collections[0].designer_name, "Chanel",
            "the second spelling of a Designer"
        );
        assert_eq!(
            page.image_collections[2].season,
            Season {
                year: 1995,
                term: SeasonTerm::FallWinter
            }
        );
        assert_eq!(
            (
                page.image_collections[1].category,
                page.image_collections[1].kind
            ),
            (Category::HauteCouture, ImageCollectionKind::Runway)
        );
    }

    #[test]
    fn parses_the_mens_listing() {
        let page = firstview()
            .parse_listing(&url("men", 0), MEN_0)
            .expect("the listing parses");

        assert_eq!(refs(&page), ["57861", "57879", "57865"]);
        assert!(page.further_pages.is_empty());
        assert!(
            page.image_collections
                .iter()
                .all(|descriptor| descriptor.gender == Gender::Men)
        );
    }

    #[test]
    fn a_page_with_no_count_is_an_error() {
        let err = firstview()
            .parse_listing(&url("women", 0), NO_COUNT)
            .expect_err("a page with no number in cd_results is an error");
        assert!(
            err.to_string().contains("no result count"),
            "the error says what went wrong: {err:#}"
        );
    }

    #[test]
    fn zero_results_is_an_empty_listing() {
        let page = firstview()
            .parse_listing(&url("women", 0), EMPTY)
            .expect("a really empty listing parses");
        assert!(page.image_collections.is_empty());
        assert!(page.further_pages.is_empty());
    }

    #[test]
    fn an_unmapped_row_is_skipped() {
        let page = firstview()
            .parse_listing(&url("women", 0), BRIDAL)
            .expect("the page itself parses");
        assert!(
            page.image_collections.is_empty(),
            "the Bridal row waits for #22"
        );
    }

    #[test]
    fn parses_an_image_collection_page() {
        let firstview = firstview();
        let url =
            firstview.image_collection_page_url("https://fake.test/collection_images.php?id=58096");
        let page = firstview
            .parse_image_collection(&url, COLLECTION_58096)
            .expect("the Image Collection page parses");

        assert_eq!(page.reported_count, 3, "span.info's picture count");
        assert_eq!(
            page.images
                .iter()
                .map(|image| image.source_ref.as_str())
                .collect::<Vec<_>>(),
            ["9234467", "9234468", "9234469"],
            "the image ids in page order"
        );
        assert_eq!(
            page.images[0].source_url, "https://fake.test/files/58096/9234467-6ac40651e6d08.jpg",
            "the full image, without thumb_"
        );
        assert_eq!(
            page.images[2].source_url,
            "https://fake.test/files/58096/9234469-6ac406568475d.jpg"
        );
    }

    #[test]
    fn parses_a_second_image_collection_page() {
        let page = firstview()
            .parse_image_collection(
                "https://fake.test/collection_images.php?id=58097&list=all",
                COLLECTION_58097,
            )
            .expect("the Image Collection page parses");

        assert_eq!(page.reported_count, 2);
        assert_eq!(
            page.images
                .iter()
                .map(|image| image.source_ref.as_str())
                .collect::<Vec<_>>(),
            ["9234582", "9234584"]
        );
    }

    #[test]
    fn the_image_collection_page_is_asked_for_all_images() {
        assert_eq!(
            firstview()
                .image_collection_page_url("https://fake.test/collection_images.php?id=58096"),
            "https://fake.test/collection_images.php?id=58096&list=all"
        );
    }
}
