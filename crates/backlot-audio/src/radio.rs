use std::collections::BTreeMap;

use backlot_bridge::hash_canonical_str;
use serde::{Deserialize, Serialize};

/// Default deterministic shuffle seed for [`VirtualRadioRegistry`].
pub const DEFAULT_RADIO_SHUFFLE_SEED: u64 = 0xBACC_1077_54AF_F1E5;

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn build_station_order(spec: &RadioStationSpec, shuffle_seed: u64) -> Vec<usize> {
    let n = spec.tracks.len();
    let mut order: Vec<usize> = (0..n).collect();
    if !spec.shuffle || n < 2 {
        return order;
    }
    let mut state = hash_canonical_str(&spec.id)
        ^ shuffle_seed
        ^ (n as u64).wrapping_mul(0x517C_C1B7_2722_0A95);
    for (idx, track) in spec.tracks.iter().enumerate() {
        state = splitmix64(state ^ hash_canonical_str(&track.id).wrapping_add(idx as u64));
    }
    for i in (1..n).rev() {
        state = splitmix64(state);
        let j = (state as usize) % (i + 1);
        order.swap(i, j);
    }
    // Guarantee `shuffle: true` never degenerates to unshuffled identity order for `n >= 2`.
    if order.iter().enumerate().all(|(i, &idx)| i == idx) {
        order.rotate_left(1);
    }
    order
}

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
#[derive(Debug, Clone)]
pub struct VirtualRadioRegistry {
    stations: BTreeMap<String, RadioStationSpec>,
    station_orders: BTreeMap<String, Vec<usize>>,
    station_phase_offsets_sec: BTreeMap<String, f64>,
    active_station: Option<String>,
    shuffle_seed: u64,
}

impl Default for VirtualRadioRegistry {
    fn default() -> Self {
        Self::with_seed(DEFAULT_RADIO_SHUFFLE_SEED)
    }
}

impl VirtualRadioRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a [`VirtualRadioRegistry`] with an explicit deterministic seed for `shuffle: true` stations.
    pub fn with_seed(shuffle_seed: u64) -> Self {
        Self {
            stations: BTreeMap::new(),
            station_orders: BTreeMap::new(),
            station_phase_offsets_sec: BTreeMap::new(),
            active_station: None,
            shuffle_seed,
        }
    }

    pub fn shuffle_seed(&self) -> u64 {
        self.shuffle_seed
    }

    /// Update the deterministic shuffle seed and recompute cached playlist orders for all stations.
    pub fn set_shuffle_seed(&mut self, shuffle_seed: u64) {
        self.shuffle_seed = shuffle_seed;
        for (id, spec) in &self.stations {
            self.station_orders
                .insert(id.clone(), build_station_order(spec, shuffle_seed));
        }
    }

    /// Inspect the resolved playback track-index order for `station_id`.
    pub fn playlist_order(&self, station_id: &str) -> Option<&[usize]> {
        self.station_orders.get(station_id).map(Vec::as_slice)
    }

    pub fn register_station(&mut self, spec: RadioStationSpec) {
        let order = build_station_order(&spec, self.shuffle_seed);
        self.station_phase_offsets_sec
            .entry(spec.id.clone())
            .or_insert(0.0);
        self.station_orders.insert(spec.id.clone(), order);
        self.stations.insert(spec.id.clone(), spec);
    }

    pub fn unregister_station(&mut self, station_id: &str) -> bool {
        if self.active_station.as_deref() == Some(station_id) {
            self.active_station = None;
        }
        self.station_phase_offsets_sec.remove(station_id);
        self.station_orders.remove(station_id);
        self.stations.remove(station_id).is_some()
    }

    pub fn clear(&mut self) {
        self.stations.clear();
        self.station_orders.clear();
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
        let order = self.station_orders.get(station_id);
        let track_count = station.tracks.len();
        for pos in 0..track_count {
            let track_idx = order
                .and_then(|ord| ord.get(pos).copied())
                .filter(|&i| i < track_count)
                .unwrap_or(pos);
            let track = &station.tracks[track_idx];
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
        let last_idx = order
            .and_then(|ord| ord.last().copied())
            .filter(|&i| i < track_count)
            .unwrap_or(track_count - 1);
        let last = &station.tracks[last_idx];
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
