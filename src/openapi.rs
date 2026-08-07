use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "QC 检测报告管理 API",
        version = "0.1.0",
        description = "面向 AI、代码生成器和前端的机器可读 API 合约。"
    ),
    servers((url = "/")),
    paths(
        crate::customers::list, crate::customers::create,
        crate::customers::rename, crate::customers::remove,
        crate::templates::upload, crate::templates::list,
        crate::templates::get_one, crate::templates::download,
        crate::templates::set_product_model, crate::templates::activate,
        crate::templates::parse_suggestion, crate::templates::queue_parse,
        crate::templates::list_items, crate::templates::create_item,
        crate::templates::update_item, crate::templates::delete_item,
        crate::templates::list_product_models,
        crate::workbooks::upload_workbook, crate::workbooks::list_candidates,
        crate::workbooks::create_templates, crate::workbooks::preview, crate::workbooks::download,
        crate::app::healthz, crate::app::whoami
    ),
    components(schemas(
        crate::repo::Customer, crate::repo::ProductModel,
        crate::repo::TemplateVersion, crate::repo::TemplateStatus,
        crate::customers::CustomerPayload, crate::templates::ProductModelPayload,
        crate::templates::DownloadUrl,
        crate::repo::DetectionItem, crate::repo::DetectionItemInput, crate::repo::ItemType,
        crate::repo::TemplateParseSuggestion, crate::repo::ParseSuggestionStatus,
        crate::repo::TemplateWorkbook, crate::repo::TemplateCandidate, crate::repo::CandidateStatus,
        crate::repo::CandidatePreview, crate::repo::CandidateCell, crate::repo::TemplateFile,
        crate::workbooks::WorkbookUploadResponse, crate::workbooks::CreateTemplatesPayload,
        crate::workbooks::CreateCandidate, crate::workbooks::CreateResult,
        UploadTemplateRequest, ApiErrorResponse, HealthResponse, WhoAmIResponse
    )),
    modifiers(&SecurityAddon)
)]
pub struct ApiDoc;

#[derive(utoipa::ToSchema)]
pub struct UploadTemplateRequest {
    #[schema(value_type = String, format = "binary")]
    pub file: Vec<u8>,
}

#[derive(utoipa::ToSchema)]
pub struct ApiErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(utoipa::ToSchema)]
pub struct HealthResponse {
    pub status: String,
    pub db: String,
}

#[derive(utoipa::ToSchema)]
pub struct WhoAmIResponse {
    pub sub: String,
    pub name: String,
}

struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer_auth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .build(),
                ),
            );
        }
    }
}
