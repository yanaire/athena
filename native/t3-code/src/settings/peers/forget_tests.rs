use super::*;

fn observe(ctx: &Context, page: &mut Page, owner: Option<egui::Id>) -> bool {
    let mut same = false;
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| same = page.observe_forget(ui, owner));
    });
    same
}

#[test]
fn replacement_access_change_and_return_invalidate_a_prior_forget() {
    let ctx = Context::default();
    let owner = Some(egui::Id::new("a"));
    let mut page = Page {
        links: json!({"links":[{
            "environmentId":"lab",
            "linkedAt":"2026-10-02T00:00:00Z",
            "access":"read-only",
            "status":"offline"
        }]}),
        ..Default::default()
    };
    assert!(!observe(&ctx, &mut page, owner));
    for (field, replacement) in [
        ("linkedAt", "2026-10-02T00:00:01Z"),
        ("access", "full-access"),
        ("status", "connected"),
    ] {
        page.confirm = "lab".into();
        assert!(observe(&ctx, &mut page, owner));
        assert_eq!(page.confirm, "lab");
        page.links["links"][0][field] = json!(replacement);
        assert!(!observe(&ctx, &mut page, owner));
        assert!(page.confirm.is_empty());
    }
    page.confirm = "lab".into();
    assert!(!observe(&ctx, &mut page, None));
    assert!(!observe(&ctx, &mut page, owner));
    assert!(page.confirm.is_empty());
    page.confirm = "lab".into();
    let _ = ctx.run(Default::default(), |_| {});
    assert!(!observe(&ctx, &mut page, owner));
    assert!(page.confirm.is_empty());
}
