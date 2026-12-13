//! Only the user's text belongs in window state. Never serialize forge
//! credentials, repository contents or a confirmation for a pending action.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct DraftBook {
    saved: BTreeMap<String, Value>,
    active: Option<String>,
    sending: Option<(String, &'static str, Value)>,
}
fn typed(v: &Value, k: &str) -> bool {
    !s(v, k).is_empty()
}

impl Forge {
    pub fn from_window(window: &Value) -> Self {
        let saved = serde_json::from_value(window["forgeDrafts"].clone()).unwrap_or_default();
        Self {
            book: DraftBook {
                saved,
                ..Default::default()
            },
            ..Default::default()
        }
    }
    // The initial routing reply pins the draft owner. A refresh may confirm the
    // same account but must never silently switch an in-progress review.
    pub(super) fn accepts_review_account(&self, routed: &Value) -> bool {
        let pin = &self.reference["expectedAccountId"];
        !s(routed, "accountId").trim().is_empty() && (pin.is_null() || pin == &routed["accountId"])
    }
    pub(super) fn review_ready(&self, pending: bool) -> bool {
        !pending
            && self.reference["expectedAccountId"].is_string()
            && self.accepts_review_account(&self.review.identity)
    }
    fn key(&self) -> Option<String> {
        if !self.selected() {
            return None;
        }
        if self.pr() && !self.reference["expectedAccountId"].is_string() {
            return None;
        }
        Some(
            fields(
                &self.reference,
                &[
                    "projectId",
                    "tracker",
                    "host",
                    "scope",
                    "key",
                    "repository",
                    "number",
                    "expectedAccountId",
                ],
            )
            .to_string(),
        )
    }
    fn snapshot(&self) -> Value {
        let r = &self.review;
        let mut doc = json!({});
        if typed(&self.form, "comment") {
            doc["comment"] = fields(&self.form, &["comment", "internal"]);
        }
        if let Some(editor) = &self.editor
            && ["title", "body", "labels", "assignees"]
                .iter()
                .any(|key| typed(editor, key))
        {
            doc["issue"] = fields(
                editor,
                &["title", "body", "labels", "assignees", "template"],
            );
        }
        if r.edit["metadata"] != true && typed(&r.edit, "body") {
            doc["edit"] = fields(&r.edit, &["id", "body", "kind", "reply"]);
        }
        if r.has_review() {
            doc["review"] = json!({"head":r.head,"report":fields(&r.report,&["verdict","body","visible"]),
                "inline":r.inline,"drafts":r.drafts});
        }
        doc
    }
    fn apply_snapshot(&mut self, doc: &Value) {
        self.form["comment"] = doc["comment"]["comment"].clone();
        self.form["internal"] = doc["comment"]["internal"].clone();
        if doc["issue"].is_object() {
            self.editor = Some(doc["issue"].clone());
        }
        let r = &mut self.review;
        r.edit = doc["edit"].clone();
        if let Some(saved) = doc.get("review") {
            r.report = saved["report"].clone();
            r.head = saved["head"].clone();
            r.inline = saved["inline"].clone();
            r.drafts = rows(saved, "drafts").to_vec();
        }
    }
    pub(super) fn open_draft(&mut self) {
        let Some(key) = self.key() else { return };
        if self.book.active.as_ref() == Some(&key) {
            return;
        }
        if self.book.active.is_some() {
            self.cache_draft();
            self.form = json!({});
            self.review.clear_composer();
            self.review.edit = Value::Null;
        }
        if let Some(doc) = self.book.saved.remove(&key) {
            self.apply_snapshot(&doc);
            self.notice = Banner::Local("Saved draft restored.", "저장된 초안을 불러왔습니다.");
        }
        self.book.active = Some(key);
    }
    pub(super) fn cache_draft(&mut self) {
        if let Some(key) = self.book.active.take() {
            let doc = self.snapshot();
            if doc != json!({}) {
                self.book.saved.insert(key, doc);
            }
        }
    }
    pub fn draft_book(&self) -> BTreeMap<String, Value> {
        let mut out = self.book.saved.clone();
        if let Some(key) = &self.book.active {
            let doc = self.snapshot();
            if doc != json!({}) {
                out.insert(key.clone(), doc);
            }
        }
        out
    }
    pub(super) fn mark_sending(&mut self, method: &str) {
        let name = match method {
            "issues.comment" | "pullRequests.comment" => "comment",
            "issues.create" | "issues.update" => "issue",
            "pullRequests.replyToThread" | "pullRequests.updateComment" => "edit",
            "pullRequests.submitReview" => "review",
            _ => return,
        };
        if let Some(key) = self.book.active.clone() {
            self.book.sending = Some((key, name, self.snapshot()[name].take()));
        }
    }
    pub(super) fn finish_sending(&mut self, ok: bool) {
        let Some((key, name, value)) = self.book.sending.take() else {
            return;
        };
        if !ok {
            return;
        }
        if self.book.active.as_ref() == Some(&key) {
            if self.snapshot()[name] != value {
                return;
            }
            match name {
                "comment" => self.form["comment"] = json!(""),
                "review" => self.review.clear_composer(),
                "issue" => self.editor = None,
                "edit" => self.review.edit = Value::Null,
                _ => {}
            }
        } else if let Some(doc) = self.book.saved.get_mut(&key)
            && doc[name] == value
            && let Some(map) = doc.as_object_mut()
        {
            map.remove(name);
            if map.is_empty() {
                self.book.saved.remove(&key);
            }
        }
    }
}
impl pulls::Review {
    fn has_review(&self) -> bool {
        !self.drafts.is_empty()
            || typed(&self.report, "body")
            || typed(&self.inline, "body")
            || self.report["verdict"]
                .as_str()
                .is_some_and(|v| v != "comment")
    }
    pub(super) fn changed_head(&mut self, current: &Value) -> bool {
        if !self.has_review() || self.head.is_null() {
            self.head = current.clone();
        }
        self.head != *current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(account: &str) -> Forge {
        let mut f = Forge {
            page: Page::Pulls,
            reference: json!({"projectId":"p","repository":"o/r","host":"h","number":5,"expectedAccountId":account}),
            form: json!({}),
            ..Default::default()
        };
        f.open_draft();
        f
    }
    #[test]
    fn routing_can_pin_a_review_once_but_must_not_replace_its_owner() {
        let mut f = page("one");
        let first = json!({"accountId":"one","viewer":"shared"});
        let other = json!({"accountId":"two","viewer":"shared"});
        assert!(!f.review_ready(false));
        f.review.identity = first.clone();
        assert!(f.review_ready(false));
        assert!(!f.review_ready(true));
        assert!(!f.accepts_review_account(&other));
        f.review.identity = other;
        assert!(!f.review_ready(false));
        f.reference["expectedAccountId"] = Value::Null;
        assert!(!f.review_ready(false));
        assert!(f.accepts_review_account(&first));
        for bad in [Value::Null, json!(1), json!(" "), json!("")] {
            assert!(!f.accepts_review_account(&json!({"accountId":bad})));
        }
    }

    #[test]
    fn drafts_follow_author_and_pin_original_commit() {
        let mut f = page("one");
        f.form = json!({"comment":"hello","token":"do not save"});
        f.review.head = json!("old");
        f.review.drafts.push(json!({"body":"change this"}));
        let window = json!({"forgeDrafts":f.draft_book()});
        assert!(!window.to_string().contains("do not save"));
        let mut next = Forge::from_window(&window);
        next.page = Page::Pulls;
        next.reference = page("two").reference;
        next.form = json!({});
        next.open_draft();
        assert!(next.review.drafts.is_empty());
        next.reference = f.reference;
        next.open_draft();
        assert_eq!(next.form["comment"], "hello");
        assert!(next.review.changed_head(&json!("new")));
        next.mark_sending("pullRequests.comment");
        next.form["comment"] = json!("another");
        next.finish_sending(true);
        assert_eq!(next.form["comment"], "another");
        next.mark_sending("pullRequests.comment");
        next.clear_detail();
        next.finish_sending(true);
        let saved = next.draft_book();
        let draft = saved.values().next().unwrap();
        assert!(draft["comment"].is_null());
        assert_eq!(draft["review"]["head"], "old");
    }
}
