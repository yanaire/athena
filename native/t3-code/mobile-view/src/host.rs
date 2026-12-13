//! One single-column Home ↔ Thread presentation lifetime. This consumes observations;
//! it never establishes a connection or selects permissions.
mod draft;

use crate::{
    Home, Intent,
    conversation::{self, Conversation},
    paint::{Colors, centered},
};
use egui::{CentralPanel, Context, Event, FullOutput, RawInput, ScrollArea, Ui, pos2, vec2};
use std::{sync::Arc, time::Duration};
use t3_mobile_state::{
    Connection, Detail, Frame, MobileState, Origin, Scene, Shell, ThreadKey, ThreadView,
    Unavailable, Visit,
    timeline::{FeedError, LocalRead, Reader, Snapshot},
};

/// A local route/binding lifetime, not a credential or a server sequence.
/// Capture it when admitting input or starting a read; never restamp a late result.
#[derive(Clone)]
pub struct Ticket(Arc<()>);

/// Borrowed display values from this ticket's authorized read only.
pub enum Page<'a> {
    Home(&'a Home<'a>),
    Thread {
        title: &'a str,
        subtitle: &'a str,
        snapshot: &'a Snapshot<'a>,
        local: Option<&'a LocalRead<'a>>,
    },
    /// There is no authorized detail to show yet. Retain navigation, not the last frame.
    Pending,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Opened(ThreadKey),
    Returned,
    /// The host may use history(ticket) to start a read; no request has run yet.
    LoadEarlier,
    /// Non-navigation controls explicitly enabled by the embedding list controller.
    List(Intent),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rejected {
    Stale,
    Hidden,
    WrongPage,
    Feed(FeedError),
}

#[must_use]
pub struct Output {
    /// Present even a blank rejection frame: never leave an earlier transcript on screen.
    pub frame: FullOutput,
    pub action: Result<Option<Action>, Rejected>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Binding {
    view: ThreadView,
    connection: Connection,
    shell: Shell,
    detail: Detail,
    audience: Option<Reader>,
}

/// Create at the authenticated Home boundary. Drop the host, its context and any
/// renderer-owned frame/texture state on logout; do not reuse them across accounts.
pub struct Host {
    ctx: Context,
    app: MobileState,
    ticket: Ticket,
    scope: u64,
    visit: Option<Visit<ThreadKey>>,
    binding: Option<Binding>,
    reader: Option<Visit<Reader>>,
    covered: bool,
    suspended: bool,
    drafts: draft::Drafts,
}

impl Host {
    pub fn at_home(app: MobileState) -> Option<Self> {
        (app.scene() == Scene::Home).then(|| Self {
            ctx: Context::default(),
            app,
            ticket: Ticket(Arc::new(())),
            scope: 0,
            visit: None,
            binding: None,
            reader: None,
            covered: false,
            suspended: false,
            drafts: draft::Drafts::default(),
        })
    }

    /// Set fonts, visuals and a repaint callback on this context. Present its FullOutput
    /// using this same context's tessellator, including both texture delta phases.
    pub fn context(&self) -> &Context {
        &self.ctx
    }
    pub fn scene(&self) -> Scene<'_> {
        self.app.scene()
    }
    pub fn ticket(&self) -> Ticket {
        self.ticket.clone()
    }
    pub fn thread_deadline(&self) -> Option<Duration> {
        self.app.thread_deadline()
    }

    /// Optional local history state. No button is shown until the authorized
    /// caller supplies a Head. Invalidate and re-observe before replacing the
    /// authoritative source. Applying a page still requires its original Request.
    pub fn history(&mut self, ticket: &Ticket) -> Option<t3_mobile_state::history::History<'_>> {
        if !self.current(ticket) || self.suspended || self.covered {
            return None;
        }
        self.app.history(self.reader.as_ref()?)
    }

    fn current(&self, ticket: &Ticket) -> bool {
        Arc::ptr_eq(&self.ticket.0, &ticket.0)
    }

    fn rotate(&mut self) {
        self.drafts.detach(&self.ctx);
        self.ticket = Ticket(Arc::new(()));
        self.scope = self.scope.wrapping_add(1);
        self.ctx.memory_mut(|memory| memory.stop_text_input());
        self.ctx.request_repaint();
    }

    /// Call synchronously when the current authorized data source is replaced or
    /// revoked, including a reconnect to the same named environment. A thread must
    /// be observed again before it can display any data.
    pub fn invalidate(&mut self) {
        self.drafts.text.clear();
        self.unbind();
    }

    fn unbind(&mut self) {
        if let Some(visit) = &self.visit {
            self.app.bind_timeline(visit, Reader::Guest);
        }
        self.binding = None;
        self.reader = None;
        self.rotate();
    }

    /// The owner supplies a complete, already authorized observation, not a guest's
    /// assertion or a delta. A new rendering ticket follows any binding change.
    pub fn observe(
        &mut self,
        ticket: &Ticket,
        now: Duration,
        frame: &Frame<'_>,
        audience: Reader,
    ) -> bool {
        let Some(visit) = &self.visit else {
            return false;
        };
        if !self.current(ticket) || self.suspended || !self.app.observe(visit, now, frame) {
            return false;
        }
        let Scene::Thread(_, view) = self.app.scene() else {
            return false;
        };
        let covered = !frame.focused || frame.has_inspector;
        let allowed = !covered
            && view == ThreadView::Chat
            && frame.read.registered
            && frame.environment.is_some_and(|e| e.enabled)
            && !matches!(frame.read.connection, Connection::Unsupported)
            && !frame.removed_by_shell
            && matches!(frame.read.detail, Detail::Cached | Detail::Live)
            && frame.selected.is_some_and(|s| !s.archived_or_deleted)
            && audience != Reader::Guest;
        // An owner may leave and return to the same authorized thread. A
        // revocation or known deletion must not resurrect that owner's text.
        if audience != Reader::Operator
            || !frame.read.registered
            || frame.environment.is_none_or(|e| !e.enabled)
            || frame.removed_by_shell
            || frame.read.detail == Detail::Deleted
            || frame.selected.is_some_and(|s| s.archived_or_deleted)
        {
            self.drafts.text.remove(visit.key());
        }
        let binding = Binding {
            view,
            connection: frame.read.connection,
            shell: frame.read.shell,
            detail: frame.read.detail,
            audience: allowed.then_some(audience),
        };
        if self.binding != Some(binding) || self.covered != covered {
            self.covered = covered;
            self.binding = Some(binding);
            self.reader = self
                .app
                .bind_timeline(visit, binding.audience.unwrap_or(Reader::Guest));
            self.rotate();
        }
        true
    }

    /// A system Back gesture must belong to this foreground visit too.
    pub fn back(&mut self, ticket: &Ticket) -> bool {
        if self.visit.is_none() || !self.current(ticket) || self.covered || self.suspended {
            return false;
        }
        self.app.home();
        self.visit = None;
        self.unbind();
        true
    }

    /// Frame and input belong to one ticket. The native caller supplies logical
    /// points and unconsumed safe-area insets in RawInput. No OS APIs are invoked.
    pub fn run(
        &mut self,
        ticket: &Ticket,
        mut input: RawInput,
        page: Page<'_>,
        text_scale: f32,
    ) -> Output {
        let scale = if text_scale.is_finite() {
            text_scale.clamp(0.8, 2.)
        } else {
            1.
        };
        let blurred = !input.focused
            || input
                .events
                .iter()
                .any(|e| matches!(e, Event::WindowFocused(false)));
        let current = self.current(ticket);
        if current && blurred && !self.suspended {
            self.suspended = true;
            self.unbind();
        } else if !blurred && current {
            self.suspended = false;
        }
        let hidden = self.suspended || self.covered;
        if !current || hidden {
            input.hovered_files.clear();
            input.dropped_files.clear();
            input.events.clear();
            input.events.push(Event::PointerGone);
        } else if self.drafts.enabled {
            // Questions and approval feedback require their own controllers.
            let available = match &page {
                Page::Thread { snapshot, .. } => snapshot.notices.is_none_or(|notice| {
                    !notice.value.pending_input && notice.value.pending_approvals == 0
                }),
                _ => false,
            };
            if available {
                self.drafts.prepare(&self.ctx, &mut input);
            } else {
                self.drafts.detach(&self.ctx);
            }
        }
        let mut action = Ok(None);
        let frame = self.ctx.clone().run(input, |ctx| {
            CentralPanel::default()
                .frame(egui::Frame::NONE.fill(ctx.style().visuals.panel_fill))
                .show(ctx, |ui| {
                    action = if !current {
                        Err(Rejected::Stale)
                    } else if hidden {
                        Err(Rejected::Hidden)
                    } else {
                        ui.push_id(("single-pane", self.scope), |ui| {
                            self.paint(ui, &page, scale)
                        })
                        .inner
                    };
                });
        });
        // Commit navigation once after egui finishes all layout passes.
        match &action {
            Ok(Some(Action::Opened(key))) => {
                self.visit = Some(self.app.open_thread(key.clone(), Origin::Explicit));
                self.rotate();
            }
            Ok(Some(Action::Returned)) => {
                self.back(ticket);
            }
            _ => {}
        }
        if !current {
            self.ctx.request_repaint();
        } else if action.is_err() {
            self.drafts.detach(&self.ctx);
        }
        Output { frame, action }
    }

    fn paint(
        &mut self,
        ui: &mut Ui,
        page: &Page<'_>,
        scale: f32,
    ) -> Result<Option<Action>, Rejected> {
        match (self.app.scene(), page) {
            (Scene::Home, Page::Home(list)) => {
                let list = Home {
                    text_scale: scale,
                    ..**list
                };
                Ok(list.show(ui, &self.app).map(|intent| match intent {
                    Intent::Open(key) => Action::Opened(key),
                    other => Action::List(other),
                }))
            }
            (Scene::Thread(_, view), Page::Pending) => {
                let status = match (view, self.binding) {
                    (ThreadView::Chat, Some(Binding { audience: None, .. })) => {
                        Some("Thread unavailable")
                    }
                    (_, None) | (ThreadView::Chat | ThreadView::Opening, _) => None,
                    (ThreadView::ConnectionWait { retrying: true }, _) => {
                        Some("Connecting to environment")
                    }
                    (ThreadView::ConnectionWait { retrying: false }, _) => {
                        Some("Can't reach environment")
                    }
                    (ThreadView::Unavailable(Unavailable::UnknownEnvironment), _) => {
                        Some("Environment not added")
                    }
                    (ThreadView::Unavailable(Unavailable::Unsupported), _) => {
                        Some("Client not supported")
                    }
                    (ThreadView::Unavailable(Unavailable::SwitchedOff), _) => {
                        Some("Environment is switched off")
                    }
                    _ => Some("Thread not found"),
                };
                Ok(fallback(ui, scale, status).then_some(Action::Returned))
            }
            (
                Scene::Thread(_, ThreadView::Chat),
                Page::Thread {
                    title,
                    subtitle,
                    snapshot,
                    local,
                },
            ) => {
                let reader = self.reader.as_ref().ok_or(Rejected::Hidden)?;
                let conversation = Conversation {
                    reader,
                    scope: self.scope,
                    title,
                    subtitle,
                    text_scale: scale,
                    back: true,
                    history: true,
                };
                let regions = self.drafts.regions(ui.available_rect_before_wrap(), scale);
                let mut feed = regions.map(|(area, _)| {
                    let mut child =
                        ui.new_child(egui::UiBuilder::new().id_salt("transcript").max_rect(area));
                    child.shrink_clip_rect(area);
                    child
                });
                let clicked = conversation
                    .show(
                        feed.as_mut().unwrap_or(ui),
                        &mut self.app,
                        Snapshot { ..**snapshot },
                        local.map(|r| LocalRead { ..*r }),
                    )
                    .map_err(Rejected::Feed)?;
                if let Some((_, rect)) = regions
                    && clicked != Some(conversation::Intent::Back)
                {
                    self.drafts.show(ui, snapshot.key, rect, scale);
                } else {
                    self.drafts.hide(&self.ctx);
                }
                Ok(clicked.map(|intent| match intent {
                    conversation::Intent::Back => Action::Returned,
                    conversation::Intent::LoadEarlier => Action::LoadEarlier,
                }))
            }
            _ => Err(Rejected::WrongPage),
        }
    }
}

fn fallback(ui: &mut Ui, scale: f32, status: Option<&str>) -> bool {
    let bounds = ui.available_rect_before_wrap();
    if !bounds.is_finite() || bounds.width() < 200. || bounds.height() < 120. {
        return false;
    }
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    let colors = Colors::new(ui);
    let back = conversation::header(ui, scale, colors, "Thread", "", true);
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .min_scrolled_height(1.)
        .show(ui, |ui| {
            // LoadingScreen's compact wordmark sits above the message; only
            // the loading state animates. No polling or retry goes with it.
            let width = (ui.available_width() - 32.).min(256.);
            let brand = status
                .is_none()
                .then(|| centered(ui.painter(), "T3 Code", 18. * scale, width, colors.fg));
            let label = centered(
                ui.painter(),
                status.unwrap_or("Opening thread…"),
                16. * scale,
                width,
                colors.fg,
            );
            let content_h = label.size().y + brand.as_ref().map_or(0., |b| b.size().y + 72.);
            let height = (content_h + 24.).max(ui.available_height());
            let (_, area) = ui.allocate_space(vec2(ui.available_width(), height));
            let p = ui.painter_at(area);
            let x = area.center().x;
            let mut y = area.center().y - content_h / 2.;
            if let Some(brand) = brand {
                let next = y + brand.size().y + 20.;
                p.galley(pos2(x, y), brand, colors.fg);
                y = next;
                let spinner =
                    egui::Rect::from_center_size(pos2(x, y + label.size().y + 36.), vec2(32., 32.));
                egui::Spinner::new()
                    .color(colors.muted)
                    .paint_at(ui, spinner);
            }
            p.galley(pos2(x, y), label, colors.fg);
        });
    back
}
