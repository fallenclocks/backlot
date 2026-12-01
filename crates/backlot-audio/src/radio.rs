use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Single audio track entry inside a virtual radio station playlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioTrackSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    pub source_path: String,
    pub duration_sec: f32,
    #[serde(default)]
    pub is_dj_intro: bool,
}

/// Declarative custom virtual radio station (`[[radio_stations]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioStationSpec {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub frequency_mhz: f32,
    #[serde(default)]
    pub shuffle: bool,
    pub tracks: Vec<RadioTrackSpec>,
}

/// Currently playing track metadata synchronized to simulation/game clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NowPlayingTrack {
    pub station_id: String,
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub offset_sec: f32,
    pub duration_sec: f32,
}

/// Host registry of pack-registered virtual radio stations with deterministic clock sync.
#[derive(Debug, Clone, Default)]
pub struct VirtualRadioRegistry {
    stations: BTreeMap<String, RadioStationSpec>,
    station_phase_offsets_sec: BTreeMap<String, f64>,
    active_station: Option<String>,
}

impl VirtualRadioRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_station(&mut self, spec: RadioStationSpec) {
        self.station_phase_offsets_sec
            .entry(spec.id.clone())
            .or_insert(0.0);
        self.stations.insert(spec.id.clone(), spec);
    }

    pub fn unregister_station(&mut self, station_id: &str) -> bool {
        if self.active_station.as_deref() == Some(station_id) {
            self.active_station = None;
        }
        self.station_phase_offsets_sec.remove(station_id);
        self.stations.remove(station_id).is_some()
    }

    pub fn clear(&mut self) {
        self.stations.clear();
        self.station_phase_offsets_sec.clear();
        self.active_station = None;
    }

    pub fn stations(&self) -> impl Iterator<Item = &RadioStationSpec> {
        self.stations.values()
    }

    pub fn station_count(&self) -> usize {
        self.stations.len()
    }

    pub fn active_station_id(&self) -> Option<&str> {
        self.active_station.as_deref()
    }

    /// Tune to `station_id`, or `None` to turn off custom radio. Returns `false` if unknown ID.
    pub fn tune(&mut self, station_id: Option<&str>) -> bool {
        let Some(id) = station_id else {
            self.active_station = None;
            return true;
        };
        if self.stations.contains_key(id) {
            self.active_station = Some(id.to_string());
            true
        } else {
            false
        }
    }

    /// Advance the active station's clock phase cleanly to the start of the next track.
    pub fn next_track(&mut self, clock_sec: f64) -> Option<NowPlayingTrack> {
        let current = self.now_playing(clock_sec)?;
        let remaining = f64::from((current.duration_sec - current.offset_sec).max(0.01));
        if let Some(phase) = self.station_phase_offsets_sec.get_mut(&current.station_id) {
            *phase += remaining + 0.001;
        }
        self.now_playing(clock_sec)
    }

    /// Resolve active track & mid-track playback offset modulo playlist duration.
    pub fn now_playing(&self, clock_sec: f64) -> Option<NowPlayingTrack> {
        let station_id = self.active_station.as_deref()?;
        let station = self.stations.get(station_id)?;
        if station.tracks.is_empty() {
            return None;
        }
        let total_dur: f64 = station
            .tracks
            .iter()
            .map(|t| f64::from(t.duration_sec.max(0.1)))
            .sum();
        if total_dur <= 0.0 {
            return None;
        }
        let phase = self
            .station_phase_offsets_sec
            .get(station_id)
            .copied()
            .unwrap_or(0.0);
        let clock = if clock_sec.is_finite() {
            clock_sec.max(0.0)
        } else {
            0.0
        };
        let mut cursor = (clock + phase).rem_euclid(total_dur);
        for track in &station.tracks {
            let dur = f64::from(track.duration_sec.max(0.1));
            if cursor < dur {
                return Some(NowPlayingTrack {
                    station_id: station.id.clone(),
                    track_id: track.id.clone(),
                    title: track.title.clone(),
                    artist: track.artist.clone(),
                    offset_sec: cursor as f32,
                    duration_sec: track.duration_sec,
                });
            }
            cursor -= dur;
        }
        let last = station.tracks.last()?;
        Some(NowPlayingTrack {
            station_id: station.id.clone(),
            track_id: last.id.clone(),
            title: last.title.clone(),
            artist: last.artist.clone(),
            offset_sec: 0.0,
            duration_sec: last.duration_sec,
        })
    }
}
