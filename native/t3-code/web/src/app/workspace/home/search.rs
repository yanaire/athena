use super::*;
pub(super) const LIST_ID: &str = "sidebar-thread-search-results";

pub(super) fn result_id(i: usize) -> String {
    format!("sidebar-thread-search-result-{i}")
}

impl Home {
    pub(super) fn clear_search(&mut self) {
        self.timer = None;
        self.hits.clear();
        self.search.clear();
    }

    pub(super) fn find(&mut self, ctx: &Context<Self>) {
        self.timer = None;
        let ticket = self.hits.start();
        let api = ctx.props().session.bus.clone();
        let query = self.search.clone();
        ctx.link().send_future(async move {
            let result = api
                .request(
                    "orchestration.searchThreads",
                    json!({"query":query,"limit":100}),
                )
                .await;
            Msg::Results(ticket, result)
        });
    }

    pub(super) fn search_keyboard(&self, ctx: &Context<Self>) -> Callback<KeyboardEvent> {
        let query = self.search.clone();
        let has_hits = self.hits.active().is_some();
        ctx.link().batch_callback(move |event: KeyboardEvent| {
            if keyboard::reserved(&event) {
                return None;
            }
            let input = event.target_dyn_into::<HtmlInputElement>()?;
            // A composing edit may already be in the DOM but not the state.
            if input.value() != query {
                return None;
            }
            let msg = match event.key().as_str() {
                "Escape" if !query.is_empty() => Msg::Search(String::new()),
                "ArrowDown" if has_hits => Msg::SearchStep(true),
                "ArrowUp" if has_hits => Msg::SearchStep(false),
                "Enter" if has_hits => Msg::SearchOpen,
                _ => return None,
            };
            event.prevent_default();
            event.stop_propagation();
            Some(msg)
        })
    }

    pub(super) fn result_list(&self, ctx: &Context<Self>) -> Html {
        if self.hits.entries().is_empty() {
            return html! {<div class="project-list"><p class="empty" role="status">{if self.timer.is_some()||self.hits.pending(){"검색 중…"}else{"대화가 없습니다."}}</p></div>};
        }
        html! {<div id={LIST_ID} class="project-list search-results" role="listbox" aria-label="대화 검색 결과">
          {for self.hits.entries().iter().enumerate().map(|(index, row)| self.row(ctx,row,Some(index)))}
        </div>}
    }

    pub(super) fn reveal_result(&mut self) {
        let Some(index) = self.hits.take_reveal() else {
            return;
        };
        let Some(list) = document().get_element_by_id(LIST_ID) else {
            return;
        };
        let Some(row) = document().get_element_by_id(&result_id(index)) else {
            return;
        };
        let viewport = list.get_bounding_client_rect();
        let bounds = row.get_bounding_client_rect();
        if bounds.top() < viewport.top() {
            list.set_scroll_top(list.scroll_top() + (bounds.top() - viewport.top()).floor() as i32);
        } else if bounds.bottom() > viewport.bottom() {
            list.set_scroll_top(
                list.scroll_top() + (bounds.bottom() - viewport.bottom()).ceil() as i32,
            );
        }
    }
}
