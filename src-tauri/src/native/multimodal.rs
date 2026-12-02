use super::{unavailable, NativeHost, Result};
use athena_core::{
    image::{normalize_image, validate_images_per_turn},
    EngineError, ImagePart,
};
use athena_providers::ConfiguredProvider;
use athena_storage::DesktopStore;
use serde_json::{json, Value};
use std::sync::Arc;

pub type ImageEditionInput = athena_core::engineering::ArtifactPin;

pub(super) struct RunImages {
    pub(super) parts: Vec<ImagePart>,
    pub(super) metadata: Value,
}

pub(super) async fn load(
    host: &Arc<NativeHost>,
    provider: &ConfiguredProvider,
    model: &str,
    project: &str,
    editions: Option<Vec<ImageEditionInput>>,
) -> Result<Option<RunImages>> {
    let Some(editions) = editions.filter(|editions| !editions.is_empty()) else {
        return Ok(None);
    };
    validate_images_per_turn(&editions)?;
    if !provider
        .negotiated_capabilities(model)
        .await?
        .model_image_input_verified()
    {
        return Err(EngineError::new(
            "unsupported_capability",
            "The selected model is not verified for image input.",
        ));
    }
    let host = Arc::clone(host);
    let project = project.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        normalize_editions(&host.store, &project, editions)
    })
    .await
    .map_err(|_| unavailable())?
    .map(Some)
}

fn normalize_editions(
    store: &DesktopStore,
    project: &str,
    editions: Vec<ImageEditionInput>,
) -> Result<RunImages> {
    let mut parts = Vec::with_capacity(editions.len());
    let mut metadata = Vec::with_capacity(editions.len());
    for edition in editions {
        let (receipt, bytes) = store.publication(project, &edition.name, edition.version)?;
        if receipt.sha256 != edition.sha256 {
            return Err(EngineError::new(
                "integrity_error",
                "The image pin does not match the stored edition.",
            ));
        }
        let image = normalize_image(&bytes)?.into_image_part();
        metadata.push(json!({
            "name": receipt.name,
            "version": receipt.version,
            "sha256": image.sha256,
            "mimeType": image.mime_type,
            "width": image.width,
            "height": image.height,
        }));
        parts.push(image);
    }
    Ok(RunImages {
        parts,
        metadata: json!({"images": metadata}),
    })
}
