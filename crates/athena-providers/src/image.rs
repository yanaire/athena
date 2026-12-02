use athena_core::{image::validate_images_per_turn, EngineError, ImagePart, ModelRequest, Role};
use sha2::{Digest, Sha256};
use std::ops::Deref;

pub(crate) struct ImageRequest<'a> {
    request: &'a ModelRequest,
    images: &'a [ImagePart],
    target: Option<usize>,
}

impl<'a> ImageRequest<'a> {
    pub(crate) fn new(
        request: &'a ModelRequest,
        images: &'a [ImagePart],
    ) -> Result<Self, EngineError> {
        validate_images_per_turn(images)?;
        let target = if images.is_empty() {
            None
        } else {
            let index = request
                .messages
                .iter()
                .rposition(|message| message.role == Role::User)
                .ok_or_else(|| {
                    EngineError::new("provider_request", "Image input requires a user message.")
                })?;
            for image in images {
                image.validate_payload()?;
            }
            Some(index)
        };
        Ok(Self {
            request,
            images,
            target,
        })
    }

    pub(crate) fn parts(&self, index: usize) -> &'a [ImagePart] {
        if self.target == Some(index) {
            self.images
        } else {
            &[]
        }
    }

    pub(crate) fn prefix_fingerprint(&self, end: usize) -> Result<[u8; 32], EngineError> {
        let parts = self
            .target
            .filter(|&target| target < end)
            .map_or(&[][..], |target| self.parts(target));
        let mut hash = Sha256::new();
        // ImagePart serializes its verified digest, keeping image bytes out of continuation state.
        serde_json::to_writer(&mut hash, &(&self.messages[..end], parts))
            .map_err(|_| crate::vendor::invalid_stream())?;
        Ok(hash.finalize().into())
    }
}

impl Deref for ImageRequest<'_> {
    type Target = ModelRequest;

    fn deref(&self) -> &Self::Target {
        self.request
    }
}

pub(crate) fn unsupported() -> EngineError {
    EngineError::new(
        "unsupported_capability",
        "The selected model is not verified for image input.",
    )
}

pub(crate) fn request_byte_limit(images: &[ImagePart], text_limit: usize) -> usize {
    // The wire formats add object keys and a MIME type around the base64 data.
    text_limit
        + images
            .iter()
            .map(|image| image.base64_data().len() + 256)
            .sum::<usize>()
}
