use async_trait::async_trait;
use athena_core::{
    EngineError, ImagePart, ModelDelta, ModelRequest, Provider, ProviderRunState, TurnEnd,
};

/// Attaches in-memory images to the current user turn at the provider boundary.
pub struct WithRunImages<'a> {
    provider: &'a dyn Provider,
    images: &'a [ImagePart],
}

impl<'a> WithRunImages<'a> {
    pub fn new(provider: &'a dyn Provider, images: &'a [ImagePart]) -> Self {
        Self { provider, images }
    }
}

#[async_trait]
impl Provider for WithRunImages<'_> {
    fn id(&self) -> &str {
        self.provider.id()
    }

    async fn stream_in_run(
        &self,
        request: &ModelRequest,
        state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.provider
            .stream_with_images_in_run(request, self.images, state, emit)
            .await
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.provider
            .stream_with_images(request, self.images, emit)
            .await
    }
}
