use super::*;
use crate::sidebar_time::{compact_label, timestamp};

// One aligned timer for the entire list. Only time labels subscribe, so a
// minute rollover never re-enters Home::update, marks a visit or edits a draft.
#[derive(Clone, Copy, PartialEq)]
struct Minute(i64);

pub(super) struct Clock {
    minute: Minute,
    timer: Timeout,
}

impl Clock {
    fn next_tick(ctx: &Context<Self>, at: i64) -> Timeout {
        let link = ctx.link().clone();
        let delay = 60_000 - at.rem_euclid(60_000);
        Timeout::new(delay as u32, move || link.send_message(()))
    }
}

impl Component for Clock {
    type Message = ();
    type Properties = yew::html::ChildrenProps;
    fn create(ctx: &Context<Self>) -> Self {
        let at = now();
        Self {
            minute: Minute(at),
            timer: Self::next_tick(ctx, at),
        }
    }
    fn update(&mut self, ctx: &Context<Self>, _: ()) -> bool {
        let at = now();
        self.timer = Self::next_tick(ctx, at);
        self.minute = Minute(at);
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        html! {<ContextProvider<Minute> context={self.minute}>{ctx.props().children.clone()}</ContextProvider<Minute>>}
    }
}

#[derive(Properties, PartialEq)]
struct Stamp {
    at: i64,
    iso: String,
}

#[function_component]
fn ActivityTime(props: &Stamp) -> Html {
    let minute = use_context::<Minute>().map_or_else(now, |value| value.0);
    let label = compact_label(props.at, minute);
    let description = if label == "지금" {
        "최근 활동 지금".to_owned()
    } else {
        format!("최근 활동 {label} 전")
    };
    html! {<time datetime={props.iso.clone()} title={time(&props.iso)} aria-label={description}>{label}</time>}
}

pub(super) fn render(thread: &Value) -> Html {
    let Some(at) = timestamp(thread) else {
        return Html::default();
    };
    let Some(date) = chrono::DateTime::from_timestamp_millis(at) else {
        return Html::default();
    };
    html! {<ActivityTime {at} iso={date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)}/>}
}
