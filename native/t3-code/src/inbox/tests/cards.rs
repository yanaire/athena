use super::*;

fn cards() -> Driver {
    let mut d = Driver::new();
    d.cards = true;
    d.now = 120_000;
    d.shell["projects"] = json!([
        {"id":"private-p","title":"연구 문서","workspaceRoot":"/private-path"},
        {"id":"private-q","title":"여러 프로젝트를 동시에 진행하는 긴 프로젝트 이름","workspaceRoot":"/private-path"}
    ]);
    d.shell["threads"][0]["runningSubagentCount"] = json!(0);
    d.shell["threads"][0]["updatedAt"] = json!("1970-01-01T00:00:59Z");
    d.shell["threads"][1]["pendingGuestMessageCount"] = json!(1);
    d.frame(vec![]);
    d
}

fn has(out: &FullOutput, r: Rect, label: &str) -> bool {
    texts(out).any(|s| r.contains(s.pos) && s.galley.text() == label)
}

#[test]
fn tall_and_folded_cards_keep_titles_status_and_worker_counts_separate() {
    let mut d = cards();
    for dark in [true, false] {
        apply(&d.ctx, dark, [61, 91, 203]);
        for width in [144., 188., 228., 344.] {
            d.width = width;
            for count in [1, 12, 1234, u64::MAX] {
                d.shell["threads"][1]["runningSubagentCount"] = json!(count);
                let out = d.frame(vec![]);
                let a = d.regions["private-a"].1;
                let b = d.regions["private-b"].1;
                assert_eq!(a.size(), vec2(width, 60.));
                assert_eq!(b.size(), vec2(width, 78.));
                assert!(has(&out, a, "1분"));
                assert!(has(&out, b, "승인 필요"));
                assert!(has(&out, b, &count.to_string()));
                assert!(texts(&out).all(|s| !s.galley.text().contains("private-")));
                let mut labels = Vec::new();
                for text in texts(&out).filter(|s| b.contains(s.pos)) {
                    let r = Rect::from_min_size(text.pos, text.galley.size());
                    assert!(b.contains_rect(r), "{r:?}");
                    for old in &labels {
                        assert!(!r.intersects(*old), "{r:?} vs {old:?}");
                    }
                    labels.push(r);
                    if text.galley.text() == TITLE {
                        assert!(text.galley.elided && text.galley.rows.len() == 1);
                        assert!(r.top() >= b.top() + 30.);
                    }
                }
                assert!(out.shapes.iter().any(|s|matches!(&s.shape,Shape::Circle(c) if b.contains(c.center) && c.fill==Color32::from_rgb(217,148,45))));
                assert!(
                    out.shapes.iter().any(
                        |s| matches!(&s.shape,Shape::Rect(r) if r.rect==a && r.fill==surface())
                    )
                );
            }
        }
    }
}

#[test]
fn public_labels_are_not_inferred_from_ids_paths_or_link_targets() {
    let mut d = cards();
    d.shell["projects"][0]["title"] = json!("private-p");
    d.shell["projects"][1]["title"] = json!("/private-path/project");
    d.shell["threads"][1]["runningSubagentCount"] = json!(0);
    d.shell["threads"][1]["pullRequests"] = json!([{"source":"stack-dismissed","number":86785}]);
    d.shell["threads"][0]["pullRequests"] =
        json!([{"source":"manual","number":83258,"url":"https://private-host"}]);
    d.shell["threads"][0]["issues"] = json!([{"displayKey":"private-issue"}]);
    d.shell["threads"][0]["providerInstanceId"] = json!("private-provider");
    let out = d.frame(vec![]);
    let a = d.regions["private-a"].1;
    let b = d.regions["private-b"].1;
    assert_eq!(b.height(), 60.);
    assert_eq!(a.height(), 78.);
    assert!(has(&out, a, "프로젝트") && has(&out, b, "프로젝트"));
    assert!(has(&out, a, "PR 1개  이슈 1개"));
    assert!(texts(&out).all(|t| !t.galley.text().contains("private-")));
    d.mouse(a.center(), PointerButton::Primary, true);
    let out = d.mouse(a.center(), PointerButton::Primary, false);
    let info = out
        .platform_output
        .events
        .iter()
        .map(|e| e.widget_info())
        .find(|i| i.typ == egui::WidgetType::SelectableLabel)
        .unwrap();
    let label = info.label.as_deref().unwrap();
    assert!(!label.contains("private-") && !label.contains("83258"));
    assert!(label.contains("최근 활동 1분 전") && label.contains("PR 1개  이슈 1개"));
    assert_eq!(info.selected, Some(true));
}

#[test]
fn time_tick_search_and_unread_receipts_change_paint_not_selection() {
    let mut d = cards();
    let (id, r) = d.regions["private-a"];
    d.now = 119_999;
    assert!(has(&d.frame(vec![]), r, "지금"));
    d.now += 1;
    assert!(has(&d.frame(vec![]), r, "1분"));
    d.shell["threads"][0]["status"] = json!("running");
    d.shell["threads"][0]["activityRunStartedAt"] = json!("1970-01-01T00:01:01Z");
    assert!(has(&d.frame(vec![]), r, "작업 중 59초"));
    d.now += 1000;
    assert!(has(&d.frame(vec![]), r, "작업 중 1분"));
    d.search = true;
    assert!(has(&d.frame(vec![]), r, "1분"));
    d.search = false;
    d.active = "private-b".into();
    d.shell["threads"][0]["status"] = json!("completed");
    d.shell["threads"][0]["latestRunId"] = json!("private-run");
    d.shell["threads"][0]["latestRunCompletedAt"] = json!("1970-01-01T00:01:01Z");
    d.shell["threads"][0]["lastVisitedAt"] = json!("1970-01-01T00:01:00Z");
    let out = d.frame(vec![]);
    assert!(has(&out, r, "완료"));
    assert!(
        out.shapes.iter().any(
            |s| matches!(&s.shape,Shape::Circle(c) if r.contains(c.center) && c.fill==accent())
        )
    );
    d.shell["threads"][0]["lastVisitedAt"] = json!("1970-01-01T00:01:01Z");
    let out = d.frame(vec![]);
    assert!(has(&out, r, "지금"));
    assert!(
        !out.shapes
            .iter()
            .any(|s| matches!(&s.shape,Shape::Circle(c) if r.contains(c.center)))
    );
    assert_eq!(d.regions["private-a"], (id, r));
    assert!(d.visits.is_empty());
}

#[test]
fn metadata_is_one_hit_target_and_focus_survives_reorder_and_height_changes() {
    let mut d = cards();
    let (id, b) = d.regions["private-b"];
    let bot = b.right_bottom() - vec2(30., 16.);
    d.mouse(bot, PointerButton::Secondary, true);
    d.mouse(bot, PointerButton::Secondary, false);
    d.frame(vec![]);
    assert_eq!(d.menu.as_deref(), Some("private-b"));
    assert!(d.visits.is_empty());
    d.key(Key::Escape);
    d.frame(vec![]);
    d.mouse(bot, PointerButton::Primary, true);
    let out = d.mouse(bot, PointerButton::Primary, false);
    let label = out
        .platform_output
        .events
        .iter()
        .map(|e| e.widget_info())
        .find_map(|i| i.label.as_deref())
        .unwrap();
    assert!(label.contains("승인 필요") && label.contains("서브에이전트 12개 실행 중"));
    assert!(!label.contains("private-"));
    assert_eq!(d.visits, [("private-q".into(), "private-b".into())]);
    d.ctx.memory_mut(|m| m.request_focus(id));
    d.shell["threads"][1]["runningSubagentCount"] = json!(0);
    d.shell["threads"][1]["pendingRuntimeRequest"] = Value::Null;
    d.shell["threads"][1]["pendingGuestMessageCount"] = json!(0);
    d.frame(vec![]);
    assert_eq!(d.regions["private-b"].1.height(), 60.);
    assert!(d.regions["private-b"].1.top() > b.top());
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(id));
    d.key(Key::Enter);
    assert_eq!(d.visits.last().unwrap().1, "private-b");
    assert_eq!(d.visits.len(), 2);
    let pos = d.regions["private-a"].1.center();
    d.mouse(pos, PointerButton::Primary, true);
    d.shell["threads"][1]["pendingRuntimeRequest"] = json!({"kind":"approval"});
    d.frame(vec![]);
    d.mouse(pos, PointerButton::Primary, false);
    assert_eq!(
        d.visits.len(),
        2,
        "must not switch into the row that moved under the pointer: {:?}",
        d.visits
    );
}

#[test]
fn moving_a_held_secondary_target_does_not_open_the_wrong_menu() {
    let mut d = cards();
    let pos = d.regions["private-b"].1.center();
    d.mouse(pos, PointerButton::Secondary, true);
    d.shell["threads"][1]["pendingRuntimeRequest"] = Value::Null;
    d.shell["threads"][1]["pendingGuestMessageCount"] = json!(0);
    d.frame(vec![]);
    d.mouse(pos, PointerButton::Secondary, false);
    d.frame(vec![]);
    assert!(d.menu.is_none());
    assert!(d.visits.is_empty());
}

#[test]
fn unlinked_or_dismissed_requests_do_not_hold_the_footer_open() {
    let mut d = cards();
    d.shell["threads"][0]["linkedPullRequest"] = json!({"number":21});
    d.frame(vec![]);
    assert_eq!(d.regions["private-a"].1.height(), 78.);
    d.shell["threads"][0]["pullRequests"] = json!([]);
    d.frame(vec![]);
    assert_eq!(d.regions["private-a"].1.height(), 60.);
    d.shell["threads"][0]["branchPullRequest"] =
        json!({"number":21,"url":"https://private-host/repo"});
    d.shell["threads"][0]["pullRequests"] =
        json!([{"source":"stack-dismissed","number":21,"url":"https://PRIVATE-host/repo"}]);
    d.frame(vec![]);
    assert_eq!(d.regions["private-a"].1.height(), 60.);
    d.shell["threads"][0]["branchPullRequest"] = json!({"number":22});
    d.frame(vec![]);
    assert_eq!(d.regions["private-a"].1.height(), 78.);
}

#[test]
fn locale_keeps_approval_selection_tags_and_exact_counts_in_both_languages() {
    use crate::locale::{Language, activate};
    let mut d = cards();
    d.width = 239.;
    d.shell["threads"][0]["title"] = json!("새 대화");
    d.shell["threads"][0]["pullRequests"] = json!([{"number":579}]);
    d.shell["threads"][0]["issues"] =
        json!([{"displayKey":"private-x"},{"displayKey":"private-y"}]);
    d.shell["threads"][1]["title"] = json!("New thread");
    d.frame(vec![]);
    let (id, b) = d.regions["private-b"];
    d.ctx.memory_mut(|m| m.request_focus(id));
    for (lang, minutes, approval, count, workers, links) in [
        (
            Language::English,
            "1m",
            "Approval",
            1,
            "1 subagent running",
            "1 PR  2 issues",
        ),
        (
            Language::Korean,
            "1분",
            "승인 필요",
            2,
            "서브에이전트 2개 실행 중",
            "PR 1개  이슈 2개",
        ),
        (
            Language::English,
            "1m",
            "Approval",
            12,
            "12 subagents running",
            "1 PR  2 issues",
        ),
    ] {
        activate(lang);
        d.shell["threads"][1]["runningSubagentCount"] = json!(count);
        let out = d.frame(vec![]);
        let a = d.regions["private-a"].1;
        assert_eq!(d.regions["private-b"], (id, b));
        assert_eq!(d.ctx.memory(|m| m.focused()), Some(id));
        for label in ["새 대화", "연구 문서", minutes, links] {
            assert!(has(&out, a, label), "{label}");
        }
        assert!(has(&out, b, "New thread") && has(&out, b, approval));
        let out = d.key(Key::Enter);
        assert!(
            out.platform_output
                .events
                .iter()
                .filter_map(|e| e.widget_info().label.as_deref())
                .any(|label| label.contains(workers)
                    && label.contains(approval)
                    && label.contains("#검토")
                    && !label.contains("private-"))
        );
    }
    assert_eq!(
        d.visits,
        vec![("private-q".to_owned(), "private-b".to_owned()); 3]
    );
}

#[test]
fn inter_title_weight_follows_the_selected_thread_without_moving_the_hit_target() {
    let mut d = cards();
    let before = d.regions.clone();
    let mut fonts = egui::FontDefinitions::default();
    heading::install(&mut fonts);
    d.ctx.set_fonts(fonts);
    let mut previous = None;
    for (selected, other) in [("private-a", "private-b"), ("private-b", "private-a")] {
        d.active = selected.into();
        let out = d.frame(vec![]);
        assert_eq!(d.regions, before);
        let face = |id: &str| {
            let card = d.regions[id].1;
            let t = texts(&out)
                .find(|s| card.contains(s.pos) && s.galley.text() == TITLE)
                .unwrap();
            let format = &t.galley.job.sections[0].format;
            assert!(t.galley.elided && t.galley.rows.len() == 1);
            assert_eq!(format.line_height, Some(20.));
            assert_eq!(format.font_id.size, 14.);
            assert!(card.contains_rect(Rect::from_min_size(t.pos, t.galley.size())));
            format.font_id.family.clone()
        };
        let pair = (face(selected), face(other));
        assert_ne!(pair.0, pair.1);
        if let Some(old) = previous.replace(pair.clone()) {
            assert_eq!(pair, old);
        }
    }
}
