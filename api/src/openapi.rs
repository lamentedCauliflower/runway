//! The OpenAPI 3.1 document, generated from the handlers' types.

use utoipa::OpenApi;
use utoipa::openapi::OpenApi as Document;
use utoipa::openapi::security::{Http, HttpAuthScheme, SecurityRequirement, SecurityScheme};

use crate::error::{ErrorBody, ErrorDetail};
use crate::routes::{
    Category, CityItem, CityList, CollectionDetail, CollectionItem, CollectionList,
    CollectionWithCover, DesignerDetail, DesignerItem, DesignerList, DesignerWithCover, Gender,
    ImageBatch, ImageCollectionItem, ImageCollectionKind, ImageItem, ImageList, ImageRendition,
    ImageRenditions, SeasonItem, SeasonList, SeasonTerm,
};

#[derive(OpenApi, Debug)]
#[openapi(
    info(
        title = "runway Catalogue API",
        version = "0.1.0",
        description = "The catalogue's Designers, Collections and Images, for Clients holding an API key."
    ),
    paths(
        crate::routes::designers,
        crate::routes::designer,
        crate::routes::collections,
        crate::routes::collection,
        crate::routes::image_collection_images,
        crate::routes::images,
        crate::routes::images_batch,
        crate::routes::image,
        crate::routes::cities,
        crate::routes::seasons,
        crate::routes::rendition
    ),
    components(schemas(
        DesignerItem,
        DesignerWithCover,
        DesignerList,
        DesignerDetail,
        CollectionItem,
        CollectionWithCover,
        CollectionList,
        CollectionDetail,
        SeasonItem,
        SeasonList,
        SeasonTerm,
        Category,
        Gender,
        CityItem,
        CityList,
        ImageCollectionItem,
        ImageCollectionKind,
        ImageItem,
        ImageList,
        ImageBatch,
        ImageRendition,
        ImageRenditions,
        ErrorBody,
        ErrorDetail
    ))
)]
struct ApiDoc;

/// The document, declaring the bearer scheme every `/v1` call uses.
pub fn document() -> Document {
    let mut document = ApiDoc::openapi();
    document
        .components
        .get_or_insert_with(Default::default)
        .add_security_scheme(
            "bearer",
            SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)),
        );
    document.security = Some(vec![SecurityRequirement::new("bearer", [] as [&str; 0])]);
    document
}

/// The browsable docs page: Scalar reads the document at `/v1/openapi.json`.
pub const DOCS_HTML: &str = include_str!("docs.html");
