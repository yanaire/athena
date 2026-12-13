//! Key a whole workspace visit, not just the composer. A shell snapshot
//! doesn't carry its environment in the current protocol. Subscribe only
//! after the config arrives; changing environment drops all children, their
//! pending callbacks and shell/thread subscriptions, even on A -> B -> A.
use super::*;
use crate::project_scope::environment;

pub(super) struct Boundary {
    source: u64,
    visit: u64,
    config: Value,
    error: String,
    known: bool,
    _stream: Option<Subscription>,
}

impl Boundary {
    fn subscribe(ctx: &Context<Self>, source: u64) -> Option<Subscription> {
        ctx.props().bus.subscribe(
            "subscribeServerConfig",
            json!({}),
            ctx.link().callback(move |reply| (source, reply)),
        )
    }

    fn invalidate(&mut self) {
        self.visit += 1;
        self.config = Value::Null;
        document().set_title("Code · Rust");
        let path = window().location().pathname().unwrap_or_default();
        if path.starts_with("/thread/") || path.starts_with("/threads/") {
            replace("/");
        }
    }
}

impl Component for Boundary {
    type Message = (u64, Reply);
    type Properties = Session;

    fn create(ctx: &Context<Self>) -> Self {
        Self {
            source: 0,
            visit: 0,
            config: Value::Null,
            known: false,
            error: String::new(),
            _stream: Self::subscribe(ctx, 0),
        }
    }

    fn changed(&mut self, ctx: &Context<Self>, old: &Session) -> bool {
        if old.bus != ctx.props().bus
            || old.auth["sessionId"] != ctx.props().auth["sessionId"]
            || old.auth["permissions"] != ctx.props().auth["permissions"]
        {
            self.invalidate();
            self.error.clear();
            self.source += 1;
            self._stream = Self::subscribe(ctx, self.source);
        }
        true
    }

    fn update(&mut self, _: &Context<Self>, (source, reply): Self::Message) -> bool {
        if self.source != source {
            return false;
        }
        let packet = match reply {
            Ok(data) => data,
            Err(msg) => {
                self.invalidate();
                self.error = msg;
                return true;
            }
        };
        let next = packet["config"].clone();
        let env = environment(&next);
        // Legacy local configurations may omit the environment entirely.
        // Never downgrade a scoped visit to that unscoped mode.
        if !next.is_object()
            || (env.trim().is_empty() && (self.known || !next["environment"].is_null()))
        {
            self.invalidate();
            self.error = "현재 환경을 확인할 수 없습니다.".into();
            return true;
        }
        if self.config.is_object() && environment(&self.config) != env {
            self.invalidate();
        }
        self.known |= !env.is_empty();
        self.error.clear();
        self.config = next;
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        if self.config.is_null() {
            return html! {<div class="loading">{if self.error.is_empty(){busy()}else{alert(&self.error)}}</div>};
        }
        html! {<home::Home key={self.visit.to_string()} session={ctx.props().clone()}
        config={self.config.clone()} switched={self.visit!=0}/>}
    }
}
