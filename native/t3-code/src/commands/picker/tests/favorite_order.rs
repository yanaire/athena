use super::*;

fn palette() -> Driver {
    let mut d = Driver::new(true);
    d.allow_favorites = true;
    d.config["providers"][1]["models"] = json!([
        {"slug":"a","name":"Alpha"},
        {"slug":"b","name":"Alpha Plus"},
        {"slug":"c","name":"Gamma"},
        {"slug":"d","name":"Delta"}
    ]);
    d.config["providers"][2]["models"] = json!([{"slug":"a","name":"Twin"}]);
    d.render();
    d
}

fn favorites(d: &mut Driver) {
    // The saved order is intentionally different. "a" is starred in the
    // other account only; neither that star nor the stale slug can promote it.
    d.config["settings"]["favorites"] = json!([
        {"provider":"other","model":"a"},
        {"provider":"expected","model":"d"},
        {"provider":"expected","model":"a-old"},
        {"provider":"expected","model":"b"}
    ]);
}

#[test]
fn only_one_account_groups_favorites_without_disturbing_source_or_ranked_order() {
    let mut d = palette();
    favorites(&mut d);
    d.render();
    let before = d.config.clone();
    assert_eq!(
        d.painted,
        [
            "Same model",
            "Alpha",
            "Alpha Plus",
            "Gamma",
            "Delta",
            "Twin"
        ]
    );
    d.browse(crate::locale::tr("Favorites", "즐겨찾기"));
    assert_eq!(d.painted, ["Alpha Plus", "Delta", "Twin"]);
    d.browse("[expected] Same provider");
    assert_eq!(d.painted, ["Alpha Plus", "Delta", "Alpha", "Gamma"]);
    // A non-favorite exact match must still outrank a favorite prefix.
    d.query("Alpha");
    assert_eq!(d.painted, ["Alpha", "Alpha Plus"]);
    assert_eq!(d.config, before);
    assert!(d.sent.is_empty() && d.starred.is_empty());
}

#[test]
fn reordering_preserves_the_highlight_by_account_and_slug_not_by_position() {
    let mut d = palette();
    d.browse("[expected] Same provider");
    assert_eq!(d.highlight(), ("a", true));
    favorites(&mut d);
    d.render();
    assert_eq!(d.painted, ["Alpha Plus", "Delta", "Alpha", "Gamma"]);
    assert_eq!(d.highlight(), ("a", true));
    d.press(Key::Enter);
    assert_eq!(d.sent, [("expected".into(), "a".into())]);
    assert!(d.starred.is_empty());
}

#[test]
fn a_reordered_model_or_star_cannot_inherit_the_old_hit() {
    for star in [false, true] {
        for intermediate_frame in [false, true] {
            let mut d = palette();
            d.browse("[expected] Same provider");
            assert_eq!(d.painted[0], "Alpha");
            let pos = if star {
                d.commands.picker.stars[0].1.center()
            } else {
                d.expected()
            };
            d.mouse(pos, true);
            favorites(&mut d);
            if intermediate_frame {
                d.render();
            }
            d.mouse(pos, false);
            d.render();
            assert!(d.sent.is_empty() && d.starred.is_empty());
            assert_eq!(d.painted[0], "Alpha Plus");
            // Fresh input at the very same point must hit just the new item.
            d.click(pos);
            if star {
                assert!(d.sent.is_empty());
                assert_eq!(
                    d.starred,
                    [FavoriteIntent {
                        provider: "expected".into(),
                        model: "b".into(),
                        favorite: false,
                    }]
                );
            } else {
                assert_eq!(d.sent, [("expected".into(), "b".into())]);
                assert!(d.starred.is_empty());
            }
        }
    }
}
