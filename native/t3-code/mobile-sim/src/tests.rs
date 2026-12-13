use super::*;

const PHONE: Size = Size {
    width: 320.,
    height: 568.,
    scale: 1.,
    top: 44.,
    left: 0.,
    bottom: 34.,
    right: 0.,
};
fn row(size: Size) -> Pos2 {
    pos2(
        size.left + (size.width - size.left - size.right) * 0.5,
        size.top + 96.,
    )
}
fn back(size: Size) -> Pos2 {
    pos2(size.left + 28., size.top + 29.)
}

#[test]
fn c_layout_and_dimension_limits() {
    use std::mem::{align_of, offset_of, size_of};
    assert_eq!(size_of::<Size>(), 28);
    assert_eq!(align_of::<Size>(), 4);
    assert_eq!(offset_of!(Size, right), 24);
    assert_eq!(size_of::<Frame>(), 32);
    assert_eq!(align_of::<Frame>(), 8);
    assert_eq!(offset_of!(Frame, length), 8);
    assert_eq!(offset_of!(Frame, width), 16);
    assert_eq!(offset_of!(Frame, scene), 24);
    assert_eq!(
        Size {
            width: 390.,
            height: 844.,
            scale: 3.,
            ..PHONE
        }
        .pixels(),
        Some([1170, 2532])
    );
    assert_eq!(
        Size {
            width: 430.5,
            height: 932.5,
            scale: 3.,
            ..PHONE
        }
        .pixels(),
        Some([1292, 2798])
    );
    for bad in [
        Size {
            scale: f32::NAN,
            ..PHONE
        },
        Size {
            left: f32::INFINITY,
            ..PHONE
        },
        Size {
            height: -1.,
            ..PHONE
        },
        Size {
            width: 199.,
            ..PHONE
        },
        Size {
            bottom: 401.,
            ..PHONE
        },
        Size {
            width: 2048.,
            height: 2048.,
            scale: 4.,
            ..PHONE
        },
        Size { scale: 0., ..PHONE },
    ] {
        assert_eq!(bad.pixels(), None);
        let frame = t3_sim_frame(bad, DRAW, 0., 0.);
        assert!(frame.rgba.is_null());
        assert_eq!((frame.length, frame.scene), (0, 0));
    }
    for (phase, x, y) in [(7, 0., 0.), (MOVE, f32::NAN, 1.), (UP, 2., f32::INFINITY)] {
        let frame = t3_sim_frame(PHONE, phase, x, y);
        assert!(frame.rgba.is_null());
        assert_eq!(frame.length, 0);
    }
}

#[test]
fn production_views_return_real_tap_targets_and_the_read_only_conversation() {
    for size in [
        PHONE,
        Size {
            width: 390.,
            height: 844.,
            scale: 3.,
            top: 59.,
            ..PHONE
        },
        Size {
            width: 844.,
            height: 390.,
            scale: 2.,
            top: 0.,
            left: 59.,
            right: 59.,
            bottom: 21.,
        },
    ] {
        let mut screen = screen::Screen::new().unwrap();
        let mut pointer = Pointer::default();
        let mut step = |phase, pos| {
            let events = pointer.encode(size, phase, pos);
            let (output, changed) = screen.run(size.raw(events)).unwrap();
            assert!(output.platform_output.commands.is_empty());
            assert!(output.platform_output.ime.is_none());
            let labels = output
                .shapes
                .into_iter()
                .filter_map(|s| {
                    let egui::Shape::Text(label) = s.shape else {
                        return None;
                    };
                    Some((
                        label.galley.text().to_owned(),
                        label.galley.rect.translate(label.pos.to_vec2()),
                    ))
                })
                .collect::<Vec<_>>();
            assert!(
                !labels
                    .iter()
                    .any(|(t, _)| t.contains("sim-local") || t.contains("Ask anything"))
            );
            (labels, changed)
        };
        step(DRAW, Pos2::ZERO);
        let (home, _) = step(DRAW, Pos2::ZERO);
        assert!(
            home.iter()
                .any(|(title, bounds)| title == screen::TITLE && bounds.top() >= size.top),
            "{home:?}"
        );
        assert!(!step(DOWN, row(size)).1);
        assert!(step(UP, row(size)).1);
        let (thread, _) = step(CANCEL, Pos2::ZERO);
        assert!(
            thread
                .iter()
                .any(|(title, _)| title.starts_with("Where does my draft")),
            "{thread:?}"
        );
        assert!(!step(DOWN, back(size)).1);
        assert!(step(UP, back(size)).1);
        let (returned, _) = step(CANCEL, Pos2::ZERO);
        assert!(
            !returned
                .iter()
                .any(|(title, _)| title.starts_with("Where does my draft"))
        );
        assert!(returned.iter().any(|(title, _)| title == screen::TITLE));
    }
}

#[test]
fn touch_release_reports_the_displayed_frame_not_the_previous_one() {
    let mut fixture = Simulator::new().unwrap();
    let step = |app: &mut Simulator, phase, pos, expected| {
        let frame = app.frame(PHONE, phase, pos).unwrap();
        assert_eq!(frame.scene, expected);
        assert_eq!(frame.rgba, app.canvas.pixels.as_ptr());
        assert_eq!(frame.length, app.canvas.pixels.len());
        assert_eq!(frame.length, 320 * 568 * 4);
        assert!(
            app.canvas
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[3] == 255)
        );
    };
    step(&mut fixture, DRAW, Pos2::ZERO, 1);
    let before = fixture.canvas.pixels.clone();
    assert!(before.as_chunks::<4>().0.iter().any(|p| p[0] < 150));
    step(&mut fixture, DOWN, row(PHONE), 1);
    step(&mut fixture, UP, row(PHONE), 2);
    let thread_pixels = fixture.canvas.pixels.clone();
    let diff = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 5).count();
    assert!(diff(&before, &thread_pixels) > 1000);
    step(&mut fixture, DOWN, back(PHONE), 2);
    step(&mut fixture, UP, back(PHONE), 1);
    assert!(diff(&before, &fixture.canvas.pixels) < 100);
}

#[test]
fn unmatched_or_cancelled_touches_cannot_open_a_thread() {
    let mut pointer = Pointer::default();
    let p = row(PHONE);
    assert!(pointer.encode(PHONE, UP, p).is_empty());
    for (phase, point) in [
        (CANCEL, p),
        (MOVE, pos2(-1., 4.)),
        (UP, pos2(37., 0.)),
        (DOWN, p),
    ] {
        pointer.encode(PHONE, DOWN, p);
        assert!(pointer.down);
        let events = pointer.encode(PHONE, phase, point);
        assert!(!pointer.down);
        assert_eq!(events.last(), Some(&Event::PointerGone));
        assert!(pointer.encode(PHONE, UP, p).is_empty());
    }
}
