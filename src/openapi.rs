use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "rust-base API",
        version = "0.1.0",
        description = "Rust Web 服务模板的系统接口。"
    ),
    servers((url = "/")),
    paths(crate::app::healthz, crate::app::readyz, crate::app::whoami),
    components(schemas(
        ApiErrorResponse, HealthResponse, ReadinessResponse, WhoAmIResponse
    )),
    modifiers(&SecurityAddon)
)]
pub struct ApiDoc;

#[derive(utoipa::ToSchema)]
pub struct ApiErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(utoipa::ToSchema)]
pub struct HealthResponse {
    pub status: String,
}

#[derive(utoipa::ToSchema)]
pub struct ReadinessResponse {
    pub status: String,
    pub database: String,
    pub s3: String,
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
