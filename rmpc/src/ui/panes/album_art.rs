use std::sync::Arc;

use anyhow::Result;
use ratatui::{Frame, layout::Rect};

use super::Pane;
use crate::{
    MpdQueryResult,
    config::keys::AlbumArtActions,
    ctx::Ctx,
    shared::{
        album_art::{self, ALBUM_ART, ArtSlide},
        events::AppEvent,
        id::{self, Id},
        keys::ActionEvent,
        macros::status_error,
        mouse_event::{MouseEvent, MouseEventKind},
    },
    ui::{UiEvent, image::facade::AlbumArtFacade},
};

#[derive(Debug)]
pub struct AlbumArtPane {
    album_art: AlbumArtFacade,
    is_modal_open: bool,
    fetch_needed: bool,
    slides: Vec<ArtSlide>,
    current_slide: usize,
    slideshow_timer_id: Id,
    area: Rect,
}

impl AlbumArtPane {
    pub fn new(ctx: &Ctx) -> Self {
        Self {
            album_art: AlbumArtFacade::new(ctx),
            is_modal_open: false,
            fetch_needed: false,
            slides: Vec::new(),
            current_slide: 0,
            slideshow_timer_id: id::new(),
            area: Rect::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn current_slide_index(&self) -> usize {
        self.current_slide
    }

    fn show_slide(&mut self, ctx: &Ctx) -> Result<()> {
        match self.slides.get(self.current_slide) {
            Some(ArtSlide::Bytes(data)) => self.album_art.show(Arc::clone(data), ctx)?,
            Some(ArtSlide::File(path)) => match std::fs::read(path) {
                Ok(data) => self.album_art.show(data, ctx)?,
                Err(err) => {
                    status_error!("Failed to read album art file {}: {}", path.display(), err);
                }
            },
            None => self.album_art.show_default(ctx)?,
        }
        self.schedule_next_slide(ctx);
        Ok(())
    }

    fn advance_slide(&mut self, offset: isize, ctx: &Ctx) -> Result<()> {
        if self.slides.len() < 2 {
            return Ok(());
        }
        let len = self.slides.len().cast_signed();
        self.current_slide =
            (self.current_slide.cast_signed() + offset).rem_euclid(len).cast_unsigned();
        self.show_slide(ctx)
    }

    fn schedule_next_slide(&self, ctx: &Ctx) {
        let slideshow = &ctx.config.album_art.slideshow;
        if slideshow.enabled && !slideshow.interval.is_zero() && self.slides.len() > 1 {
            ctx.scheduler.schedule_replace(
                self.slideshow_timer_id,
                slideshow.interval,
                |(tx, _)| {
                    tx.send(AppEvent::UiEvent(UiEvent::AlbumArtSlideshowTick))?;
                    Ok(())
                },
            );
        }
    }

    fn cancel_slideshow(&self, ctx: &Ctx) {
        ctx.scheduler.cancel(self.slideshow_timer_id);
    }
}

impl Pane for AlbumArtPane {
    fn render(&mut self, _frame: &mut Frame, area: Rect, _ctx: &Ctx) -> Result<()> {
        self.area = area;
        self.album_art.set_size(area);
        Ok(())
    }

    fn calculate_areas(&mut self, area: Rect, _ctx: &Ctx) -> Result<()> {
        self.area = area;
        self.album_art.set_size(area);
        Ok(())
    }

    fn handle_action(&mut self, event: &mut ActionEvent, ctx: &mut Ctx) -> Result<()> {
        if let Some(action) = event.claim_albumart() {
            match action {
                AlbumArtActions::NextImage => self.advance_slide(1, ctx)?,
                AlbumArtActions::PreviousImage => self.advance_slide(-1, ctx)?,
            }
        }
        Ok(())
    }

    fn handle_mouse_event(&mut self, event: MouseEvent, ctx: &Ctx) -> Result<()> {
        if !self.area.contains(event.into()) {
            return Ok(());
        }

        match event.kind {
            MouseEventKind::LeftClick | MouseEventKind::ScrollDown => self.advance_slide(1, ctx),
            MouseEventKind::ScrollUp => self.advance_slide(-1, ctx),
            _ => Ok(()),
        }
    }

    fn on_hide(&mut self, ctx: &Ctx) -> Result<()> {
        self.cancel_slideshow(ctx);
        self.album_art.hide(ctx)
    }

    fn resize(&mut self, area: Rect, ctx: &Ctx) -> Result<()> {
        if self.is_modal_open {
            return Ok(());
        }
        self.album_art.set_size(area);
        self.album_art.show_current(ctx)
    }

    fn before_show(&mut self, ctx: &Ctx) -> Result<()> {
        if album_art::fetch_album_art(ctx).is_none() {
            self.album_art.show_default(ctx)?;
        }
        Ok(())
    }

    fn on_query_finished(
        &mut self,
        id: &'static str,
        data: MpdQueryResult,
        is_visible: bool,
        ctx: &Ctx,
    ) -> Result<()> {
        if !is_visible || self.is_modal_open {
            return Ok(());
        }
        match (id, data) {
            (ALBUM_ART, MpdQueryResult::AlbumArt(slides)) => {
                self.slides = slides;
                self.current_slide = 0;
                if self.slides.is_empty() {
                    self.album_art.show_default(ctx)?;
                } else {
                    self.show_slide(ctx)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn on_event(&mut self, event: &mut UiEvent, is_visible: bool, ctx: &Ctx) -> Result<()> {
        match event {
            UiEvent::SongChanged | UiEvent::Reconnected if is_visible => {
                if self.is_modal_open {
                    self.fetch_needed = true;
                    return Ok(());
                }
                self.before_show(ctx)?;
            }
            UiEvent::Displayed if is_visible && !self.is_modal_open => {
                self.album_art.show_current(ctx)?;
                self.schedule_next_slide(ctx);
            }
            UiEvent::Hidden if is_visible => {
                self.cancel_slideshow(ctx);
            }
            UiEvent::ModalOpened if is_visible => {
                if !self.is_modal_open {
                    self.cancel_slideshow(ctx);
                    self.album_art.hide(ctx)?;
                }
                self.is_modal_open = true;
            }
            UiEvent::ModalClosed if is_visible => {
                self.is_modal_open = false;

                if self.fetch_needed {
                    self.fetch_needed = false;
                    self.before_show(ctx)?;
                    return Ok(());
                }
                self.album_art.show_current(ctx)?;
                self.schedule_next_slide(ctx);
            }
            UiEvent::AlbumArtSlideshowTick
                if is_visible && !self.is_modal_open && ctx.config.album_art.slideshow.enabled =>
            {
                self.advance_slide(1, ctx)?;
            }
            UiEvent::ConfigChanged if is_visible && !self.is_modal_open => {
                self.album_art.show_current(ctx)?;
                self.cancel_slideshow(ctx);
                self.schedule_next_slide(ctx);
            }
            UiEvent::Exit => {
                self.album_art.cleanup()?;
            }
            UiEvent::ImageEncoded { data } => {
                self.album_art.display(std::mem::take(data), ctx)?;
            }
            UiEvent::ImageEncodeFailed { err } => {
                self.album_art.image_processing_failed(err, ctx)?;
            }
            _ => {}
        }

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use crossbeam::channel::{Receiver, RecvTimeoutError, Sender};
    use ratatui::layout::Rect;
    use rmpc_mpd::commands::{Song, State};
    use rstest::rstest;

    use super::AlbumArtPane;
    use crate::{
        MpdQueryResult,
        config::{Config, album_art::ImageMethod, tabs::PaneType},
        shared::{
            album_art::ArtSlide,
            events::{AppEvent, ClientRequest, WorkRequest},
            mouse_event::{MouseEvent, MouseEventKind},
            mpd_query::MpdQuery,
        },
        tests::fixtures::{app_event_channel, client_request_channel, ctx, work_request_channel},
        ui::{
            UiEvent,
            image::facade::EncodeData,
            panes::{Pane, album_art::ALBUM_ART},
        },
    };

    fn slide(data: &[u8]) -> ArtSlide {
        ArtSlide::Bytes(Arc::new(data.to_vec()))
    }

    fn enable_slideshow(ctx: &mut crate::ctx::Ctx) {
        let mut config = Config::default();
        config.album_art.slideshow.enabled = true;
        ctx.config = std::sync::Arc::new(config);
    }

    /// Simulates the work thread finishing an encode so the facade's request
    /// queue empties and the next show sends a new [`WorkRequest`].
    fn drain_facade(pane: &mut AlbumArtPane, ctx: &crate::ctx::Ctx) {
        pane.on_event(&mut UiEvent::ImageEncoded { data: EncodeData::default() }, true, ctx)
            .unwrap();
    }

    fn recv_resize_request(rx: &Receiver<WorkRequest>) -> bool {
        matches!(rx.recv_timeout(Duration::from_millis(100)), Ok(WorkRequest::ResizeImage(_)))
    }

    #[rstest]
    fn shows_first_slide_when_multiple_arrive(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);

        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"one"), slide(b"two")]),
            true,
            &ctx,
        )
        .unwrap();

        assert!(recv_resize_request(&work_rx));
        assert_eq!(pane.current_slide_index(), 0);
    }

    #[rstest]
    fn empty_slides_show_default_art(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);

        pane.on_query_finished(ALBUM_ART, MpdQueryResult::AlbumArt(Vec::new()), true, &ctx)
            .unwrap();

        assert!(recv_resize_request(&work_rx));
    }

    #[rstest]
    fn slideshow_tick_advances_and_wraps(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);
        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"one"), slide(b"two")]),
            true,
            &ctx,
        )
        .unwrap();
        assert!(recv_resize_request(&work_rx));

        drain_facade(&mut pane, &ctx);
        pane.on_event(&mut UiEvent::AlbumArtSlideshowTick, true, &ctx).unwrap();
        assert!(recv_resize_request(&work_rx));
        assert_eq!(pane.current_slide_index(), 1);

        drain_facade(&mut pane, &ctx);
        pane.on_event(&mut UiEvent::AlbumArtSlideshowTick, true, &ctx).unwrap();
        assert!(recv_resize_request(&work_rx));
        assert_eq!(pane.current_slide_index(), 0);
    }

    #[rstest]
    fn single_slide_does_not_advance(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);
        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"only")]),
            true,
            &ctx,
        )
        .unwrap();
        assert!(recv_resize_request(&work_rx));

        drain_facade(&mut pane, &ctx);
        pane.on_event(&mut UiEvent::AlbumArtSlideshowTick, true, &ctx).unwrap();

        assert!(work_rx.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(pane.current_slide_index(), 0);
    }

    #[rstest]
    fn mouse_click_inside_pane_advances(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);
        pane.calculate_areas(Rect::new(0, 0, 10, 10), &ctx).unwrap();
        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"one"), slide(b"two")]),
            true,
            &ctx,
        )
        .unwrap();
        assert!(recv_resize_request(&work_rx));
        drain_facade(&mut pane, &ctx);

        pane.handle_mouse_event(MouseEvent { x: 5, y: 5, kind: MouseEventKind::LeftClick }, &ctx)
            .unwrap();

        assert!(recv_resize_request(&work_rx));
        assert_eq!(pane.current_slide_index(), 1);
    }

    #[rstest]
    fn mouse_scroll_up_goes_to_previous_slide(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);
        pane.calculate_areas(Rect::new(0, 0, 10, 10), &ctx).unwrap();
        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"one"), slide(b"two"), slide(b"three")]),
            true,
            &ctx,
        )
        .unwrap();
        assert!(recv_resize_request(&work_rx));
        drain_facade(&mut pane, &ctx);

        pane.handle_mouse_event(MouseEvent { x: 5, y: 5, kind: MouseEventKind::ScrollUp }, &ctx)
            .unwrap();

        assert!(recv_resize_request(&work_rx));
        assert_eq!(pane.current_slide_index(), 2);
    }

    #[rstest]
    fn tick_after_slideshow_disabled_does_not_advance(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);
        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"one"), slide(b"two")]),
            true,
            &ctx,
        )
        .unwrap();
        assert!(recv_resize_request(&work_rx));
        drain_facade(&mut pane, &ctx);

        ctx.config = std::sync::Arc::new(Config::default());
        pane.on_event(&mut UiEvent::AlbumArtSlideshowTick, true, &ctx).unwrap();

        assert!(work_rx.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(pane.current_slide_index(), 0);
    }

    #[rstest]
    fn next_image_action_advances_slide(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        use crate::{
            config::keys::AlbumArtActions,
            shared::keys::{ActionEvent, actions::Actions},
        };

        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);
        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"one"), slide(b"two")]),
            true,
            &ctx,
        )
        .unwrap();
        assert!(recv_resize_request(&work_rx));
        drain_facade(&mut pane, &ctx);

        let mut event =
            ActionEvent::from(Arc::new(vec![Actions::AlbumArt(AlbumArtActions::NextImage)]));
        pane.handle_action(&mut event, &mut ctx).unwrap();

        assert!(recv_resize_request(&work_rx));
        assert_eq!(pane.current_slide_index(), 1);
    }

    #[rstest]
    fn mouse_click_outside_pane_is_ignored(
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let work_rx = work_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        enable_slideshow(&mut ctx);
        let mut pane = AlbumArtPane::new(&ctx);
        pane.calculate_areas(Rect::new(0, 0, 10, 10), &ctx).unwrap();
        pane.on_query_finished(
            ALBUM_ART,
            MpdQueryResult::AlbumArt(vec![slide(b"one"), slide(b"two")]),
            true,
            &ctx,
        )
        .unwrap();
        assert!(recv_resize_request(&work_rx));
        drain_facade(&mut pane, &ctx);

        pane.handle_mouse_event(MouseEvent { x: 50, y: 50, kind: MouseEventKind::LeftClick }, &ctx)
            .unwrap();

        assert!(work_rx.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(pane.current_slide_index(), 0);
    }

    #[rstest]
    #[case(ImageMethod::Kitty, true)]
    #[case(ImageMethod::None, false)]
    fn searches_for_album_art_before_show(
        #[case] method: ImageMethod,
        #[case] should_search: bool,
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let rx = client_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        let selected_song_id = 333;
        let mut config = Config::default();
        config.album_art.method = method;
        ctx.config = std::sync::Arc::new(config);
        ctx.queue.push(Song { id: selected_song_id, ..Default::default() });
        ctx.current_song = Some(Song { id: selected_song_id, ..Default::default() });
        ctx.status.songid = Some(selected_song_id);
        ctx.status.state = State::Play;
        let mut screen = AlbumArtPane::new(&ctx);

        screen.before_show(&ctx).unwrap();

        if should_search {
            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(100)).unwrap(),
                ClientRequest::Query(MpdQuery {
                    id: ALBUM_ART,
                    replace_id: Some(ALBUM_ART),
                    target: Some(PaneType::AlbumArt),
                    ..
                })
            ));
        } else {
            assert!(
                rx.recv_timeout(Duration::from_millis(100))
                    .is_err_and(|err| RecvTimeoutError::Timeout == err)
            );
        }
    }

    #[rstest]
    #[case(ImageMethod::Kitty, true)]
    #[case(ImageMethod::None, false)]
    fn searches_for_album_art_on_event(
        #[case] method: ImageMethod,
        #[case] should_search: bool,
        app_event_channel: (Sender<AppEvent>, Receiver<AppEvent>),
        work_request_channel: (Sender<WorkRequest>, Receiver<WorkRequest>),
        client_request_channel: (Sender<ClientRequest>, Receiver<ClientRequest>),
    ) {
        let rx = client_request_channel.1.clone();
        let mut ctx = ctx(app_event_channel, work_request_channel, client_request_channel);
        let selected_song_id = 333;
        let mut config = Config::default();
        config.album_art.method = method;
        ctx.config = std::sync::Arc::new(config);
        ctx.queue.push(Song { id: selected_song_id, ..Default::default() });
        ctx.current_song = Some(Song { id: selected_song_id, ..Default::default() });
        ctx.status.songid = Some(selected_song_id);
        ctx.status.state = State::Play;
        let mut screen = AlbumArtPane::new(&ctx);

        screen.on_event(&mut UiEvent::SongChanged, true, &ctx).unwrap();

        if should_search {
            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(100)).unwrap(),
                ClientRequest::Query(MpdQuery {
                    id: ALBUM_ART,
                    replace_id: Some(ALBUM_ART),
                    target: Some(PaneType::AlbumArt),
                    ..
                })
            ));
        } else {
            let result = rx.recv_timeout(Duration::from_millis(100));
            assert!(result.is_err_and(|err| RecvTimeoutError::Timeout == err));
        }
    }
}
