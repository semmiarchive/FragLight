// App updates: checked shortly after start and every 6 hours. A new version shows a card at the
// bottom of the sidebar. Only the explicit Update click downloads a verified
// owner-repo portable executable and starts the safe handoff.
use crate::{App, H, Msg, blocking, ca, col, mix, white};
use crate::{ACC, DIM, MONO, RED, TEXT, UI_M};
use clipforge_core::update::{self, Release,VerifiedUpdate};
use iced::widget::{Space, column, container, mouse_area, row, text};
use iced::{Background, Border, Color, Element, Length, Task, mouse};
use std::sync::Mutex;
use std::time::Duration;

const HV_GO: u32 = 0;
const HV_CHECK: u32 = 1;
pub(crate) const CURRENT_TAG:&str=concat!("v",env!("CARGO_PKG_VERSION"),"-R11");
pub(crate) fn check_current()->Result<Option<Release>,String>{update::check(CURRENT_TAG)}
#[derive(Debug,Clone)]
pub enum UpdateOutcome{Applied,Downloaded(std::path::PathBuf)}
fn finish_verified(update:VerifiedUpdate)->Result<UpdateOutcome,String>{
    update.verify()?;
    if update.request_portable_apply(CURRENT_TAG)? {return Ok(UpdateOutcome::Applied);}
    update.save_to_downloads().map(UpdateOutcome::Downloaded)
}

/// MB done, MB total of the running download
static LOADED: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));

#[derive(Debug, Clone, Default, PartialEq)]
pub enum UpState {
    #[default]
    Idle,
    Checking,
    /// checked by hand and there's nothing new
    Latest,
    Loading,
    Applying,
    Downloaded(std::path::PathBuf),
    Err(String),
}

#[derive(Default)]
pub struct UpUi {
    pub rel: Option<Release>,
    pub state: UpState,
    loaded: (f64, f64),
    checking:bool,
}

#[derive(Debug, Clone)]
pub enum UMsg {
    Check,
    AutoCheck,
    /// true when the user pressed the button (then "you're up to date" is shown)
    Checked(bool, Result<Option<Release>, String>),
    Install,
    Poll,
    Ready(Result<VerifiedUpdate,String>),
    Finished(Result<UpdateOutcome,String>),
    Reveal,
}

impl App {
    pub(crate) fn update_applying(&self)->bool {matches!(self.upd.state,UpState::Applying)}
    fn update_busy(&self)->bool {
        self.rend.busy_for_selection() || self.bc_sub().is_some() || self.cg_sub().is_some()
            || self.setup_sub().is_some() || clipforge_core::thumbnail_capture::busy()
    }
    pub(crate) fn update_check(&mut self, manual: bool) -> Task<Msg> {
        if self.upd.checking || matches!(self.upd.state, UpState::Checking | UpState::Loading | UpState::Applying) {
            return Task::none();
        }
        self.upd.checking=true;
        if manual { self.upd.state = UpState::Checking; }
        Task::perform(blocking(check_current), move |r| Msg::Upd(UMsg::Checked(manual, r)))
    }

    pub(crate) fn upd_update(&mut self, m: UMsg) -> Task<Msg> {
        // Never close the application during an active render, thumbnail,
        // bodycam, setup or other recording job. Check again after download.
        if matches!(&m,UMsg::Install|UMsg::Ready(Ok(_))) && self.update_busy() {
            self.upd.state=UpState::Err(t!("Finish the active recording or setup before updating FragLight.").into());
            return Task::none();
        }
        let u = &mut self.upd;
        match m {
            UMsg::Check => return self.update_check(true),
            UMsg::AutoCheck => return self.update_check(false),
            UMsg::Checked(manual, r) => {
                u.checking=false;
                if matches!(u.state,UpState::Loading|UpState::Applying){return Task::none();}
                match r {
                    Ok(Some(rel)) => {u.rel=Some(rel);if !matches!(u.state,UpState::Downloaded(_)){u.state=UpState::Idle;}},
                    Ok(None) => {u.rel=None;u.state=if manual{UpState::Latest}else{UpState::Idle};},
                    // Failed background check stays quiet; manual is actionable.
                    Err(e) => {u.rel=None;u.state=if manual{UpState::Err(e)}else{UpState::Idle};},
                }
            },
            UMsg::Install => {
                let Some(rel) = u.rel.clone() else { return Task::none() };
                if matches!(u.state,UpState::Loading|UpState::Applying) {
                    return Task::none();
                }
                u.state = UpState::Loading;
                u.loaded = (0.0, 0.0);
                if let Ok(mut l) = LOADED.lock() {
                    *l = (0.0, 0.0);
                }
                return Task::perform(
                    blocking(move || {
                        update::download(&rel, &|got, total| {
                            if let Ok(mut l) = LOADED.lock() {
                                *l = (got, total);
                            }
                        })
                    }),
                    |r| Msg::Upd(UMsg::Ready(r)),
                );
            }
            UMsg::Poll => u.loaded = LOADED.lock().map(|l| *l).unwrap_or_default(),
            UMsg::Ready(Ok(update)) => {
                u.state=UpState::Applying;
                return Task::perform(blocking(move||finish_verified(update)),|r|Msg::Upd(UMsg::Finished(r)));
            },
            UMsg::Ready(Err(e))|UMsg::Finished(Err(e)) => u.state = UpState::Err(e),
            UMsg::Finished(Ok(UpdateOutcome::Applied))=>return iced::exit(),
            UMsg::Finished(Ok(UpdateOutcome::Downloaded(path)))=>u.state=UpState::Downloaded(path),
            UMsg::Reveal=>if let UpState::Downloaded(path)=&u.state {crate::render_view::reveal(&path.to_string_lossy());},
        }
        Task::none()
    }

    pub(crate) fn upd_sub(&self) -> iced::Subscription<Msg> {
        let mut subs = vec![iced::time::every(Duration::from_secs(6 * 3600)).map(|_| Msg::Upd(UMsg::AutoCheck))];
        if self.upd.state == UpState::Loading {
            subs.push(iced::time::every(Duration::from_millis(150)).map(|_| Msg::Upd(UMsg::Poll)));
        }
        iced::Subscription::batch(subs)
    }

    fn upd_btn<'a>(&self, id: u32, label: String, msg: Msg) -> Element<'a, Msg> {
        let h = self.hv(H::Up(id));
        let b = container(text(label).font(UI_M).size(12.5).color(mix(col(crate::INK_DARK), Color::BLACK, h * 0.3)))
            .padding([6, 12])
            .style(move |_| container::Style {
                background: Some(crate::grad(1.0)),
                border: Border { radius: 8.0.into(), ..Default::default() },
                ..Default::default()
            });
        mouse_area(crate::shift::shift(b, iced::Vector::new(0.0, -h)))
            .on_press(msg)
            .on_enter(Msg::Hover(H::Up(id), true))
            .on_exit(Msg::Hover(H::Up(id), false))
            .interaction(mouse::Interaction::Pointer)
            .into()
    }

    /// Card at the bottom of the sidebar while a new version is out
    pub(crate) fn update_card(&self) -> Option<Element<'_, Msg>> {
        let u = &self.upd;
        let rel = u.rel.as_ref()?;
        let p = self.ease((5, H::Up(99)), true, 0.45);
        let mut c = column![
            text(t!("Update {v}", v = rel.version.clone())).font(UI_M).size(13.5).color(Color::WHITE),
        ]
        .spacing(8);
        match &u.state {
            UpState::Loading => {
                let (got, total) = u.loaded;
                let f = if total > 0.0 { (got / total).clamp(0.0, 1.0) as f32 } else { 0.05 };
                let n = (f * 1000.0).round().max(1.0) as u16;
                let fill = container(Space::new()).width(Length::FillPortion(n)).height(3).style(|_| container::Style { background: Some(crate::grad(1.0)), ..Default::default() });
                let bar = container(row![fill, Space::new().width(Length::FillPortion(1000u16.saturating_sub(n).max(1)))]).width(Length::Fill).style(|_| crate::bg(white(0.08)));
                let mb = if total > 0.0 { format!("{got:.0} / {total:.0} MB") } else { format!("{got:.0} MB") };
                c = c.push(bar).push(text(t!("downloading · {mb}", mb)).font(MONO).size(10.5).color(col(DIM)));
            }
            UpState::Applying => {c=c.push(text(t!("Preparing verified update...")).font(MONO).size(10.5).color(col(DIM)));},
            UpState::Downloaded(path) => {
                c=c.push(text(t!("Verified portable update saved. Open the new executable to use it.")).font(MONO).size(10.5).color(col(DIM)))
                    .push(text(path.to_string_lossy().into_owned()).font(MONO).size(10.5).color(col(DIM)))
                    .push(self.upd_btn(HV_GO,t!("Show file").into(),Msg::Upd(UMsg::Reveal)));
            },
            UpState::Err(e) => {
                c = c.push(text(clipforge_core::i18n::tr_any(e).to_owned()).font(MONO).size(10.5).color(col(RED))).push(self.upd_btn(HV_GO, t!("Try again").into(), Msg::Upd(UMsg::Install)));
            }
            _ => {
                c = c.push(text(t!("Downloads and verifies the new FragLight version")).font(MONO).size(10.5).color(col(DIM))).push(self.upd_btn(HV_GO, t!("Update").into(), Msg::Upd(UMsg::Install)));
            }
        }
        let card = container(c).padding([12, 14]).width(Length::Fill).style(|_| container::Style {
            background: Some(Background::Color(ca(ACC, 0.08))),
            border: Border { color: ca(ACC, 0.4), width: 1.0, radius: 12.0.into() },
            ..Default::default()
        });
        Some(crate::shift::shift(card, iced::Vector::new(0.0, (1.0 - p) * 12.0)).veil(Color { a: 1.0 - p, ..col(crate::BG) }, 12.0).into())
    }

    /// Line in Settings → About: check by hand and what came of it
    pub(crate) fn update_line(&self) -> Element<'_, Msg> {
        let u = &self.upd;
        let (msg, c) = match (&u.state, &u.rel) {
            (UpState::Checking, _) => (t!("checking...").to_string(), col(DIM)),
            (UpState::Loading, _) => (t!("downloading the update...").to_string(), col(ACC)),
            (UpState::Applying,_) => (t!("Preparing verified update...").to_string(),col(ACC)),
            (UpState::Downloaded(path),_) => (path.to_string_lossy().into_owned(),col(ACC)),
            (UpState::Err(e), _) => (clipforge_core::i18n::tr_any(e).to_owned(), col(RED)),
            (_, Some(r)) => (t!("version {v} is out, the Update button is in the sidebar", v = r.version.clone()), col(ACC)),
            (UpState::Latest, None) => (t!("this is the latest version").to_string(), col(TEXT)),
            _ => (String::new(), col(DIM)),
        };
        row![
            text(msg).font(MONO).size(11.5).color(c).width(Length::Fill),
            self.chip_btn(H::Up(HV_CHECK), t!("Check for updates"), Msg::Upd(UMsg::Check)),
        ]
        .spacing(16)
        .align_y(iced::Alignment::Center)
        .padding(iced::Padding { top: 10.0, ..iced::Padding::ZERO })
        .into()
    }
}
