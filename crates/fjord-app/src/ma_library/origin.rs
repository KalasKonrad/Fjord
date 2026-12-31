// ── fjord-app · ma_library/origin.rs ─────────────────────────────────────────
//   Where a thing of Music Assistant's is from, as the screens say it: "Local" for the person's own files
//   (Jellyfin, a folder, Plex …), else the service's name ("Spotify").
//   Origins         the account's sources; `Account::origins` makes one
//   label           for the lists, an item's page and the hero: "Local", "Spotify", "Local, Spotify"; "" when
//                   the whole library is from one place anyway
//   badge           for a cover: only a service's name, so own files have none
//   song            a song row's: "Local · FLAC 16/44.1", "Spotify"
// ─────────────────────────────────────────────────────────────────────────────
use fjord_music_assistant::items::{Item, Kind, Source, service_name};

const LOCAL: &str = "Local";

#[derive(Clone, Debug, Default)]
pub(super) struct Origins {
    sources: Vec<Source>,
    /// Songs come from more than one place.
    several: bool,
}

impl Origins {
    pub(super) fn new(sources: &[Source]) -> Origins {
        let mut places: Vec<String> = Vec::new();
        for source in sources.iter().filter(|s| s.songs) {
            let place = if source.streaming {
                service_name(&source.domain)
            } else {
                LOCAL.into()
            };
            if !places.contains(&place) {
                places.push(place);
            }
        }
        Origins {
            sources: sources.to_vec(),
            several: places.len() > 1,
        }
    }

    /// Of a source by its domain. One that isn't in the list has been taken off the server since.
    fn name(&self, domain: &str) -> String {
        match self.sources.iter().find(|s| s.domain == domain) {
            Some(own) if own.songs && !own.streaming => LOCAL.into(),
            _ => service_name(domain),
        }
    }

    fn names(&self, item: &Item) -> Vec<String> {
        let mut names = Vec::new();
        if !item.in_library() {
            names.push(self.name(item.domain()));
        } else if self.several && item.kind != Kind::Radio {
            // A playlist made in Music Assistant is a mix: its songs say where they're from.
            for domain in item.services.iter().filter(|d| *d != "builtin") {
                let name = self.name(domain);
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            names.sort_by_key(|n| n != LOCAL);
        }
        names.retain(|n| !n.is_empty());
        names
    }

    pub(super) fn label(&self, item: &Item) -> String {
        self.names(item).join(", ")
    }

    pub(super) fn badge(&self, item: &Item) -> String {
        let names = self.names(item);
        if names.iter().any(|n| n == LOCAL) {
            String::new()
        } else {
            names.join(", ")
        }
    }

    /// The service a song that plays comes from, by its domain ("" = not known).
    pub(super) fn playing(&self, domain: &str) -> String {
        if domain.is_empty() || !self.several {
            String::new()
        } else {
            self.name(domain)
        }
    }

    /// `named` = with where it's from. The format only of own files: a service has one for everything.
    pub(super) fn song(&self, song: &Item, named: bool) -> String {
        let own = |s: &Source| !s.streaming && song.services.contains(&s.domain);
        let own = self.sources.iter().any(own);
        let format = song.quality.as_ref().filter(|_| own);
        let format = format.map(|q| crate::music_assistant::audio_quality(q).short());
        let mut parts = vec![format.unwrap_or_default()];
        if named {
            parts.insert(0, self.label(song));
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fjord_music_assistant::Quality;

    fn source(domain: &str, streaming: bool) -> Source {
        Source {
            domain: domain.into(),
            available: true,
            streaming,
            songs: domain != "builtin",
        }
    }

    fn own(services: &[&str]) -> Item {
        Item {
            provider: "library".into(),
            kind: Kind::Track,
            services: services.iter().map(|s| s.to_string()).collect(),
            quality: Some(Quality {
                codec: "flac".into(),
                sample_rate: Some(44100),
                bits: Some(16),
                kbps: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_thing_says_where_it_is_from() {
        let all = Origins::new(&[
            source("builtin", false),
            source("jellyfin", false),
            source("spotify", true),
        ]);
        let said = |item: &Item| (all.label(item), all.badge(item));
        let is = |label: &str, badge: &str| (label.to_string(), badge.to_string());
        assert_eq!(said(&own(&["jellyfin"])), is("Local", ""));
        assert_eq!(said(&own(&["spotify"])), is("Spotify", "Spotify"));
        let both = own(&["spotify", "jellyfin"]);
        assert_eq!(said(&both), is("Local, Spotify", ""));
        assert_eq!(said(&own(&["builtin"])), is("", ""), "a mixed playlist");
        assert_eq!(said(&own(&["tidal"])), is("Tidal", "Tidal"));
        let theirs = Item {
            provider: "spotify--a1b2".into(),
            ..own(&[])
        };
        assert_eq!(said(&theirs), is("Spotify", "Spotify"));
        let station = |provider: &str| Item {
            provider: provider.into(),
            kind: Kind::Radio,
            ..own(&["ai_radio"])
        };
        assert_eq!(said(&station("library")), is("", ""));
        assert_eq!(said(&station("radiobrowser")).1, "Radio Browser");
        assert_eq!(all.song(&own(&["jellyfin"]), true), "Local · FLAC 16/44.1");
        assert_eq!(all.song(&own(&["jellyfin"]), false), "FLAC 16/44.1");
        assert_eq!(all.song(&own(&["spotify"]), true), "Spotify");
        assert_eq!(all.playing("jellyfin"), "Local");
        assert_eq!(all.playing(""), "");
    }

    /// Everything from one place: only what isn't in the library says where it is from.
    #[test]
    fn one_place_needs_no_name() {
        let one = Origins::new(&[
            source("jellyfin", false),
            source("filesystem_local", false),
            source("builtin", false),
        ]);
        let song = own(&["filesystem_local"]);
        assert_eq!((one.label(&song), one.badge(&song)), Default::default());
        assert_eq!(one.song(&song, true), "FLAC 16/44.1");
        assert_eq!(one.playing("jellyfin"), "");
        let spotify = Origins::new(&[source("spotify", true)]);
        assert_eq!(spotify.label(&own(&["spotify"])), "");
        let theirs = Item {
            provider: "spotify".into(),
            ..own(&[])
        };
        assert_eq!(spotify.badge(&theirs), "Spotify");
    }
}
