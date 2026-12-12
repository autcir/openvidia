//! Provider logos for the model lists.
//!
//! One logo per model family (the vendor prefix of the model id, or `owned_by`
//! when the id has no prefix), served from `/logos/<file>`. The same feed is
//! read by the dashboard, the Team side panel and any client that lists models.

use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

/// Family of a model id: `moonshotai/kimi-k3.1-pro` -> `moonshotai`.
/// The `openvidia` alias and prefix-free ids fall back to `owned_by`.
pub fn family(model_id: &str, owned_by: &str) -> String {
    if let Some((prefix, _)) = model_id.split_once('/')
        && !prefix.is_empty()
        && !prefix.eq_ignore_ascii_case("openvidia")
    {
        return prefix.to_ascii_lowercase();
    }
    let owner = owned_by.trim();
    if owner.is_empty() {
        "nvidia".to_string()
    } else {
        owner.to_ascii_lowercase()
    }
}

/// Families with a bundled logo.
const FAMILIES: &[&str] = &[
    "nvidia",
    "google",
    "moonshotai",
    "minimaxai",
    "stepfun-ai",
    "mistralai",
    "deepseek-ai",
    "qwen",
    "bigcode",
    "snowflake",
    "perplexity-ai",
    "poolside",
    "thinkingmachines",
    "fastino",
];

fn logo_file(family: &str) -> Option<(&'static str, &'static [u8], &'static str)> {
    Some(match family {
        "nvidia" => (
            "nvidia.png",
            include_bytes!("../web/logos/nvidia.png"),
            "image/png",
        ),
        "google" => (
            "google.png",
            include_bytes!("../web/logos/google.png"),
            "image/png",
        ),
        "moonshotai" => (
            "moonshotai.jpeg",
            include_bytes!("../web/logos/moonshotai.jpeg"),
            "image/jpeg",
        ),
        "minimaxai" => (
            "minimaxai.jpeg",
            include_bytes!("../web/logos/minimaxai.jpeg"),
            "image/jpeg",
        ),
        "stepfun-ai" => (
            "stepfun-ai.png",
            include_bytes!("../web/logos/stepfun-ai.png"),
            "image/png",
        ),
        "mistralai" => (
            "mistralai.png",
            include_bytes!("../web/logos/mistralai.png"),
            "image/png",
        ),
        "deepseek-ai" => (
            "deepseek-ai.png",
            include_bytes!("../web/logos/deepseek-ai.png"),
            "image/png",
        ),
        "qwen" => (
            "qwen.jpeg",
            include_bytes!("../web/logos/qwen.jpeg"),
            "image/jpeg",
        ),
        "bigcode" => (
            "bigcode.png",
            include_bytes!("../web/logos/bigcode.png"),
            "image/png",
        ),
        "snowflake" => (
            "snowflake.png",
            include_bytes!("../web/logos/snowflake.png"),
            "image/png",
        ),
        "perplexity-ai" => (
            "perplexity-ai.png",
            include_bytes!("../web/logos/perplexity-ai.png"),
            "image/png",
        ),
        "poolside" => (
            "poolside.png",
            include_bytes!("../web/logos/poolside.png"),
            "image/png",
        ),
        "thinkingmachines" => (
            "thinkingmachines.png",
            include_bytes!("../web/logos/thinkingmachines.png"),
            "image/png",
        ),
        "fastino" => (
            "fastino.png",
            include_bytes!("../web/logos/fastino.png"),
            "image/png",
        ),
        _ => return None,
    })
}

/// Local URL of the logo, or `None` when the family has no logo yet.
pub fn logo_url(model_id: &str, owned_by: &str) -> Option<String> {
    let file = logo_file(&family(model_id, owned_by))?.0;
    Some(format!("/logos/{}", file))
}

/// Family to URL for every bundled logo, read by clients that list models
/// without the `/v1/models` payload (the Team side panel, for instance).
pub fn catalog() -> Vec<(&'static str, String)> {
    FAMILIES
        .iter()
        .filter_map(|family| {
            let file = logo_file(family)?.0;
            Some((*family, format!("/logos/{}", file)))
        })
        .collect()
}

/// `GET /logos/<file>`: file names are matched exactly, never a path.
pub async fn serve(Path(file): Path<String>) -> Response {
    let wanted = file.trim();
    for family in FAMILIES {
        let Some((name, bytes, mime)) = logo_file(family) else {
            continue;
        };
        if wanted == name {
            return ([(header::CONTENT_TYPE, mime)], bytes).into_response();
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_comes_from_the_id_prefix() {
        assert_eq!(family("moonshotai/kimi-k3.1-pro", "nvidia"), "moonshotai");
        assert_eq!(family("Qwen/qwen3", "qwen"), "qwen");
    }

    #[test]
    fn family_falls_back_to_owner() {
        assert_eq!(family("some-model", "Snowflake"), "snowflake");
        assert_eq!(family("some-model", "  "), "nvidia");
    }

    #[test]
    fn openvidia_alias_uses_the_owner() {
        assert_eq!(family("openvidia", "nvidia"), "nvidia");
    }

    #[test]
    fn logo_url_points_at_a_known_file() {
        assert_eq!(
            logo_url("moonshotai/kimi-k3.1-pro", "nvidia").as_deref(),
            Some("/logos/moonshotai.jpeg")
        );
        assert!(logo_url("z-ai/glm-4.6", "z-ai").is_none());
    }

    #[test]
    fn catalog_covers_every_bundled_family() {
        let listed = catalog();
        assert_eq!(listed.len(), FAMILIES.len());
        for (family, url) in listed {
            assert_eq!(
                logo_url(format!("{family}/x").as_str(), "").as_deref(),
                Some(url.as_str())
            );
        }
    }
}
