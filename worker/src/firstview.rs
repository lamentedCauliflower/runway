//! firstVIEW's listing pages, mapped into the catalogue's terms.
//!
//! The structure and the field values are in `docs/research/firstview.md`.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use reqwest::StatusCode;
use reqwest::header::RETRY_AFTER;
use runway_storage::{
    Category, City, Gender, ImageCollectionDescriptor, ImageCollectionKind, ImageDescriptor,
    Season, SeasonTerm,
};
use scraper::{ElementRef, Html, Selector};

use crate::politeness::{Politeness, retry_after};
use crate::source::{ImageCollectionPage, Listing, ListingPage, Source};

pub const NAME: &str = "firstview";

/// The browser the Operator asked the Worker to look like: ADR 0004. It never
/// names the project.
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";

const LISTINGS: [Gender; 2] = [Gender::Women, Gender::Men];

#[derive(Debug, Clone)]
pub struct FirstView {
    base_url: String,
    client: reqwest::Client,
    politeness: Politeness,
}

impl FirstView {
    pub fn new(
        base_url: &str,
        user_agent: &str,
        timeout: Duration,
        politeness: Politeness,
    ) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            // No fixed rate: ADR 0004. The timeout is a request budget, not a
            // politeness setting.
            client: reqwest::Client::builder()
                .timeout(timeout)
                .user_agent(user_agent)
                .build()
                .expect("the HTTP client builds"),
            politeness,
        }
    }

    fn page_url(&self, listing: Gender, page: u32) -> String {
        let gender = match listing {
            Gender::Women => "Women",
            Gender::Men => "Men",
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
        labels: &HashMap<String, City>,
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
        let place = text_of(info.select(&selector("span.place")).next()).unwrap_or_default();

        if type_text == "Street Style" {
            tracing::debug!(
                designer = %designer_name,
                "skipping a Street Style listing row"
            );
            return None;
        }
        let Some(season) = season(&season_text) else {
            tracing::warn!(
                designer = %designer_name,
                season = %season_text,
                "skipping a listing row whose Season the catalogue cannot map yet"
            );
            return None;
        };
        let Some(kind) = kind_of(&type_text) else {
            tracing::warn!(
                designer = %designer_name,
                kind = %type_text,
                "skipping a listing row whose type the catalogue cannot map yet"
            );
            return None;
        };
        let Some(category) = category_of(&type_text, &nature) else {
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
            city: city_of(labels, &place),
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

    fn listing_of(&self, url: &str) -> Option<Gender> {
        if url.contains("s_g=Women") {
            Some(Gender::Women)
        } else if url.contains("s_g=Men") {
            Some(Gender::Men)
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
        // A page with no count is push-back, which the Source reports: the
        // failed attempt still goes through the bounded retries.
        let (result_count, page_count) = parse_counts(&results.text().collect::<String>())
            .inspect_err(|_| self.politeness.pushed_back(None))?;
        let labels = city_labels(&document);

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
                .filter_map(|(title, info)| self.row(title, info, &labels))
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
        // firstVIEW serves a page with the odd byte that is not UTF-8, its
        // charset=UTF-8 header notwithstanding, and the rows parse regardless.
        Ok(String::from_utf8_lossy(&self.fetch_bytes(url).await?).into_owned())
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let _permit = self.politeness.acquire().await;
        let response = match self.client.get(url).send().await {
            Ok(response) => response,
            Err(err) => {
                if err.is_timeout() {
                    self.politeness.pushed_back(None);
                }
                return Err(err).with_context(|| format!("fetching {url}"));
            }
        };
        if response.status() == StatusCode::TOO_MANY_REQUESTS || response.status().is_server_error()
        {
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| retry_after(value, SystemTime::now()));
            self.politeness.pushed_back(retry_after);
        }
        let response = response
            .error_for_status()
            .with_context(|| format!("fetching {url}"))?;
        let bytes = response
            .bytes()
            .await
            .with_context(|| format!("reading the body of {url}"))?;
        self.politeness.succeeded();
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

/// `type` decides before `nature` does: a Bridal presentation is Category Bridal
/// and kind runway whatever its `nature` says, so it stays apart from the
/// Designer's Ready-to-Wear Collection of the same Season.
fn kind_of(type_text: &str) -> Option<ImageCollectionKind> {
    match type_text {
        "Bridal Collection" => Some(ImageCollectionKind::Runway),
        _ => kind(type_text),
    }
}

fn category_of(type_text: &str, nature: &str) -> Option<Category> {
    match type_text {
        "Bridal Collection" => Some(Category::Bridal),
        _ => category(nature),
    }
}

/// The page's `s_p` options, "Country - City", keyed by the City trimmed and
/// lowercased. The page carries two identical selects, so a map de-duplicates
/// them; odd labels such as "Bali - Bali" are taken as given. Keyed by the City
/// alone, so two labels naming one City in two Countries keep the last; the
/// ticket gives no rule there and no row needs one.
fn city_labels(document: &Html) -> HashMap<String, City> {
    let mut labels = HashMap::new();
    for option in document.select(&selector("select[name=s_p] option")) {
        if option.value().attr("value").is_none_or(str::is_empty) {
            continue; // the "All" option
        }
        let label = option.text().collect::<String>();
        let Some((country, name)) = label.trim().split_once(" - ") else {
            continue;
        };
        let (country, name) = (country.trim(), name.trim());
        if name.is_empty() {
            continue;
        }
        labels.insert(
            name.to_lowercase(),
            City {
                country: country.to_string(),
                name: name.to_string(),
            },
        );
    }
    labels
}

/// Cities the page does not label, seeded with the one the sample found.
const FALLBACK_CITIES: [(&str, &str, &str); 1] = [("lima", "Peru", "Lima")];

/// A place's City: its Country from an `s_p` label, else the fallback table,
/// else none, with a warning naming the place so the table can grow.
fn city_of(labels: &HashMap<String, City>, place: &str) -> Option<City> {
    let place = place.trim();
    if place.is_empty() {
        return None;
    }
    let wanted = place.to_lowercase();
    if let Some(city) = labels.get(&wanted) {
        return Some(city.clone());
    }
    match FALLBACK_CITIES
        .iter()
        .find(|(name, _, _)| *name == wanted.as_str())
    {
        Some((_, country, name)) => Some(City {
            country: country.to_string(),
            name: name.to_string(),
        }),
        None => {
            tracing::warn!(
                place = %place,
                "a place has no Country: no s_p label and no fallback"
            );
            None
        }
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
    use crate::retry::Retry;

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
        FirstView::new(
            "https://fake.test",
            USER_AGENT,
            Duration::from_secs(30),
            Politeness::new(
                std::num::NonZeroU32::new(8).expect("eight requests"),
                Retry {
                    max_attempts: std::num::NonZeroU32::new(5).expect("five tries"),
                    base: Duration::from_secs(1),
                    cap: Duration::from_secs(10),
                },
            ),
        )
    }

    fn url(listing: Gender, page: u32) -> String {
        firstview().page_url(listing, page)
    }

    fn refs(page: &ListingPage) -> Vec<&str> {
        page.image_collections
            .iter()
            .map(|descriptor| descriptor.source_ref.as_str())
            .collect()
    }

    #[test]
    fn every_listing_has_a_url_that_names_it() {
        let firstview = firstview();
        assert_eq!(
            firstview
                .listings()
                .iter()
                .map(|listing| listing.key)
                .collect::<Vec<_>>(),
            LISTINGS
        );
        for listing in LISTINGS {
            let url = firstview.page_url(listing, 2);
            assert_eq!(firstview.listing_of(&url), Some(listing));
        }
        assert_eq!(
            firstview.listing_of("https://fake.test/collection_images.php?id=58096"),
            None,
            "an Image Collection page is no listing"
        );
    }

    fn city(country: &str, name: &str) -> Option<City> {
        Some(City {
            country: country.to_string(),
            name: name.to_string(),
        })
    }

    fn labels(page: &str) -> std::collections::HashMap<String, City> {
        city_labels(&Html::parse_document(page))
    }

    #[test]
    fn parses_the_two_identical_city_selects_once() {
        let labels = labels(WOMEN_0);

        assert_eq!(
            labels.len(),
            10,
            "the two identical selects give ten Cities"
        );
        assert_eq!(labels["paris"], city("France", "Paris").unwrap());
        assert_eq!(labels["new york"], city("USA", "New York").unwrap());
        assert_eq!(
            labels["gran canaria"],
            city("Spain", "Gran Canaria").unwrap(),
            "the City is everything after the first ' - '"
        );
        assert_eq!(
            labels["bali"],
            city("Bali", "Bali").unwrap(),
            "an odd label is taken as given"
        );
        assert_eq!(labels["india"], city("India", "India").unwrap());
    }

    #[test]
    fn splits_a_city_label_at_the_first_dash() {
        let labels = labels(
            r#"<select name="s_p">
                 <option value="">All</option>
                 <option value="1">USA - New York - Brooklyn</option>
               </select>"#,
        );

        assert_eq!(
            labels["new york - brooklyn"],
            city("USA", "New York - Brooklyn").unwrap()
        );
    }

    #[test]
    fn matches_a_place_case_insensitively_after_trimming() {
        let labels = labels(WOMEN_0);

        assert_eq!(city_of(&labels, "  pArIs "), city("France", "Paris"));
        assert_eq!(
            city_of(&labels, "LIMA"),
            city("Peru", "Lima"),
            "the fallback"
        );
        assert_eq!(city_of(&labels, "Atlantis"), None, "an unknown place");
        assert_eq!(city_of(&labels, "  "), None, "an empty place");
    }

    #[test]
    fn parses_the_rows_and_the_page_count_of_page_0() {
        let page = firstview()
            .parse_listing(&url(Gender::Women, 0), WOMEN_0)
            .expect("the listing parses");

        assert_eq!(
            refs(&page),
            ["58096", "2063", "58106", "3421", "4102", "58104"]
        );
        assert_eq!(
            page.further_pages,
            [url(Gender::Women, 1)],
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
        assert_eq!(chanel.city, city("France", "Paris"));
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
                ImageCollectionKind::Runway,
            ]
        );
    }

    #[test]
    fn parses_later_pages_without_enqueuing_more_pages() {
        let page = firstview()
            .parse_listing(&url(Gender::Women, 1), WOMEN_1)
            .expect("the listing parses");

        assert_eq!(
            refs(&page),
            [
                "58097", "3001", "54773", "57934", "57819", "57818", "2046", "58101", "58102",
                "58103", "58105", "1001", "1002", "1003"
            ],
            "every row but the Street Style one"
        );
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
    fn maps_the_city_rows() {
        let page = firstview()
            .parse_listing(&url(Gender::Women, 1), WOMEN_1)
            .expect("the listing parses");
        let row = |reference: &str| {
            page.image_collections
                .iter()
                .find(|descriptor| descriptor.source_ref == reference)
                .unwrap_or_else(|| panic!("row {reference} is parsed"))
        };

        assert_eq!(row("58101").city, city("Peru", "Lima"), "the fallback");
        assert_eq!(row("58102").city, None, "an empty place has no City");
        assert_eq!(row("58103").city, None, "an unknown place has no City");
        assert_eq!(row("58105").city, city("Italy", "Milan"));
    }

    #[test]
    fn maps_bridal_rows_regardless_of_their_nature() {
        let page = firstview()
            .parse_listing(&url(Gender::Women, 1), WOMEN_1)
            .expect("the listing parses");
        let row = |reference: &str| {
            page.image_collections
                .iter()
                .find(|descriptor| descriptor.source_ref == reference)
                .unwrap_or_else(|| panic!("row {reference} is parsed"))
        };

        let ready_to_wear = row("57819");
        assert_eq!(
            (ready_to_wear.category, ready_to_wear.kind),
            (Category::Bridal, ImageCollectionKind::Runway),
            "nature Ready-to-Wear does not decide a Bridal Collection's Category"
        );
        assert_eq!(ready_to_wear.city, city("Spain", "Barcelona"));

        let no_nature = row("2046");
        assert_eq!(
            (no_nature.category, no_nature.kind),
            (Category::Bridal, ImageCollectionKind::Runway),
            "an empty nature does not decide it either"
        );
        assert_eq!(
            no_nature.season,
            Season {
                year: 2004,
                term: SeasonTerm::YearOnly
            }
        );
        assert_eq!(no_nature.city, city("USA", "New York"));
    }

    #[test]
    fn skips_a_street_style_row() {
        let page = firstview()
            .parse_listing(&url(Gender::Women, 1), WOMEN_1)
            .expect("a Street Style row is not an error");

        assert!(
            !refs(&page).contains(&"58100"),
            "the Street Style row stores nothing"
        );
    }

    #[test]
    fn maps_the_bridal_page() {
        let page = firstview()
            .parse_listing(&url(Gender::Women, 0), BRIDAL)
            .expect("the page parses");

        assert_eq!(refs(&page), ["57820"]);
        let row = &page.image_collections[0];
        assert_eq!(row.category, Category::Bridal);
        assert_eq!(row.kind, ImageCollectionKind::Runway);
        assert_eq!(row.city, city("Spain", "Barcelona"));
    }

    #[test]
    fn parses_the_mens_listing() {
        let page = firstview()
            .parse_listing(&url(Gender::Men, 0), MEN_0)
            .expect("the listing parses");

        assert_eq!(refs(&page), ["57861", "57879", "57865"]);
        assert!(page.further_pages.is_empty());
        assert!(
            page.image_collections
                .iter()
                .all(|descriptor| descriptor.gender == Gender::Men)
        );
        assert!(
            page.image_collections
                .iter()
                .all(|descriptor| descriptor.city == city("France", "Paris"))
        );
    }

    #[test]
    fn a_page_with_no_count_is_an_error() {
        let err = firstview()
            .parse_listing(&url(Gender::Women, 0), NO_COUNT)
            .expect_err("a page with no number in cd_results is an error");
        assert!(
            err.to_string().contains("no result count"),
            "the error says what went wrong: {err:#}"
        );
    }

    #[test]
    fn zero_results_is_an_empty_listing() {
        let page = firstview()
            .parse_listing(&url(Gender::Women, 0), EMPTY)
            .expect("a really empty listing parses");
        assert!(page.image_collections.is_empty());
        assert!(page.further_pages.is_empty());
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
