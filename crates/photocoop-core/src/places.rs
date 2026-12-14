//! The name of the town a photo was taken in, from its coordinates and a list inside the
//! program: nothing is asked over the network, so no place leaves the computer.
//!
//! In Italy the municipality is the one whose boundaries hold the point, from a grid of cells
//! about 100 m wide. Elsewhere it is the nearest town, larger towns reaching further. The list
//! is made by `scripts/make-places.py`, which describes its format and where the data is from.

use std::f64::consts::PI;
use std::sync::OnceLock;

static DATA: &[u8] = include_bytes!("../data/places.bin");

/// Further than this from any town, a point has no name: the open sea, a desert.
const MAX_KM: f64 = 30.0;
/// Outside the Italian boundaries, the nearest Italian town is the right one, at sea, only when
/// its boundary is this many times nearer than the centre of any town abroad.
const SEA_RATIO: f64 = 4.0;
/// People per square km a town is taken to have, to tell how far it reaches. Measured on Italy,
/// where the right answer is known: this value names the right town most often (90%).
const DENSITY: f64 = 8000.0;
const KM_PER_DEGREE: f64 = 111.2;

/// A town with its name in the language of its country, or in English.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Town {
    pub name: &'static str,
    /// The province of an Italian town, two letters: `SI`.
    pub province: Option<&'static str>,
    /// ISO 3166 code, two letters: `IT`.
    pub country: &'static str,
}

/// The town at these coordinates, in degrees, or the nearest one.
pub fn town_at(lat: f64, lon: f64) -> Option<Town> {
    if !(lat.abs() <= 90.0 && lon.abs() <= 180.0) {
        return None;
    }
    static LIST: OnceLock<Option<List>> = OnceLock::new();
    let list = LIST.get_or_init(|| List::parse(DATA)).as_ref()?;
    list.italy.nearest(lat, lon, 0.0).map(|(town, _)| town).or_else(|| {
        let abroad = list.world.nearest(lat, lon);
        let reach = abroad.map_or(MAX_KM, |(_, km)| km / SEA_RATIO);
        list.italy.nearest(lat, lon, reach).or(abroad).map(|(town, _)| town)
    })
}

struct List {
    italy: Italy,
    world: World,
}

struct Italy {
    provinces: Vec<&'static str>,
    /// The province, as a position in `provinces`, and the name.
    towns: Vec<(u8, &'static str)>,
    south: f64,
    west: f64,
    cell_lat: f64,
    cell_lon: f64,
    /// Where the runs of each row start, south to north, and where the last ones end.
    rows: Vec<u32>,
    runs: &'static [u8],
}

struct World {
    countries: Vec<&'static str>,
    /// The squares of one degree with a town, sorted: south, west, where their towns start.
    squares: Vec<(i16, i16, u32)>,
    towns: &'static [u8],
}

impl List {
    fn parse(data: &'static [u8]) -> Option<List> {
        let mut r = Reader(data.strip_prefix(b"PCPL\x01")?);
        let provinces = (0..r.u16()?).map(|_| r.text()).collect::<Option<_>>()?;
        let towns = (0..r.u16()?).map(|_| Some((r.u8()?, r.text()?))).collect::<Option<_>>()?;
        let (south, west, cell_lat, cell_lon) = (r.f64()?, r.f64()?, r.f64()?, r.f64()?);
        let rows: Vec<u32> = (0..=r.u16()?).map(|_| r.u32()).collect::<Option<_>>()?;
        let runs = r.take(*rows.last()? as usize)?;
        let italy = Italy { provinces, towns, south, west, cell_lat, cell_lon, rows, runs };

        let countries = (0..r.u16()?).map(|_| str::from_utf8(r.take(2)?).ok()).collect::<Option<_>>()?;
        let squares = (0..r.u16()?)
            .map(|_| Some((r.u16()? as i16, r.u16()? as i16, r.u32()?)))
            .collect::<Option<_>>()?;
        let len = r.u32()? as usize;
        Some(List { italy, world: World { countries, squares, towns: r.take(len)? } })
    }
}

impl Italy {
    /// The town whose boundaries hold the point, or the nearest ones within `reach` km, with how
    /// far they are.
    fn nearest(&self, lat: f64, lon: f64, reach: f64) -> Option<(Town, f64)> {
        let km_row = self.cell_lat * KM_PER_DEGREE;
        let km_cell = self.cell_lon * KM_PER_DEGREE * lat.to_radians().cos();
        let row = ((lat - self.south) / self.cell_lat).floor() as i64;
        let cell = ((lon - self.west) / self.cell_lon).floor() as i64;
        let mut best: Option<(usize, f64)> = None;
        // The row of the point, then one row further each time, on both sides.
        for step in 0..=(reach / km_row) as i64 {
            let away = step as f64 * km_row;
            if best.is_some_and(|(_, km)| km <= away) {
                break;
            }
            for row in [row - step, row + step].iter().take(if step == 0 { 1 } else { 2 }) {
                for (from, to, town) in self.runs(*row) {
                    let aside = (from - cell).max(cell - to).max(0) as f64 * km_cell;
                    let km = away.hypot(aside);
                    if km <= reach && best.is_none_or(|(_, nearest)| km < nearest) {
                        best = Some((town, km));
                    }
                }
            }
        }
        let (town, km) = best?;
        let &(province, name) = self.towns.get(town)?;
        let province = self.provinces.get(usize::from(province)).copied();
        Some((Town { name, province, country: "IT" }, km))
    }

    /// The stretches of a row inside a town: first cell, last cell, town.
    fn runs(&self, row: i64) -> impl Iterator<Item = (i64, i64, usize)> {
        let bounds =
            usize::try_from(row).ok().and_then(|r| Some((*self.rows.get(r)?, *self.rows.get(r + 1)?)));
        let data = bounds.and_then(|(from, to)| self.runs.get(from as usize..to as usize));
        let mut r = Reader(data.unwrap_or_default());
        let (mut at, mut town) = (0i64, 0i64);
        std::iter::from_fn(move || {
            loop {
                let (cells, what) = (i64::from(r.varint()?), i64::from(r.varint()?));
                let from = at;
                at += cells;
                if what > 0 {
                    let step = what - 1;
                    town += if step % 2 == 0 { step / 2 } else { -(step + 1) / 2 };
                    return Some((from, at - 1, usize::try_from(town).ok()?));
                }
            }
        })
    }
}

impl World {
    /// The town this point most likely belongs to, and how far its centre is, in km.
    fn nearest(&self, lat: f64, lon: f64) -> Option<(Town, f64)> {
        let km_lon = KM_PER_DEGREE * lat.to_radians().cos().max(0.01);
        let (reach_lat, reach_lon) = (MAX_KM / KM_PER_DEGREE, (MAX_KM / km_lon).min(180.0));
        let mut best: Option<(Town, f64, f64)> = None;
        for south in (lat - reach_lat).floor() as i64..=(lat + reach_lat).floor() as i64 {
            for west in (lon - reach_lon).floor() as i64..=(lon + reach_lon).floor() as i64 {
                // No town is near the 180 degree line, so its other side is not looked at.
                let mut r = Reader(self.square(south as i16, west as i16));
                while let Some((town_lat, town_lon, size, country, name)) = r.town() {
                    let north = (south as f64 + town_lat - lat) * KM_PER_DEGREE;
                    let km = north.hypot((west as f64 + town_lon - lon) * km_lon);
                    let people = (f64::from(size) / 8.0).exp2();
                    let score = km * km - people / (PI * DENSITY);
                    if km <= MAX_KM && best.is_none_or(|(_, _, lowest)| score < lowest) {
                        let country = self.countries.get(usize::from(country)).copied().unwrap_or_default();
                        best = Some((Town { name, province: None, country }, km, score));
                    }
                }
            }
        }
        best.map(|(town, km, _)| (town, km))
    }

    /// The towns in a square of one degree.
    fn square(&self, south: i16, west: i16) -> &'static [u8] {
        let Ok(k) = self.squares.binary_search_by_key(&(south, west), |s| (s.0, s.1)) else { return &[] };
        let from = self.squares[k].2 as usize;
        let to = self.squares.get(k + 1).map_or(self.towns.len(), |s| s.2 as usize);
        self.towns.get(from..to).unwrap_or_default()
    }
}

/// Reads the list from its start on; `None` at its end.
struct Reader(&'static [u8]);

impl Reader {
    fn take(&mut self, len: usize) -> Option<&'static [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn f64(&mut self) -> Option<f64> {
        self.array().map(f64::from_le_bytes)
    }

    fn text(&mut self) -> Option<&'static str> {
        let len = self.u8()?;
        str::from_utf8(self.take(usize::from(len))?).ok()
    }

    fn varint(&mut self) -> Option<u32> {
        let mut n = 0;
        for shift in (0..32).step_by(7) {
            let byte = self.u8()?;
            n |= u32::from(byte & 127) << shift;
            if byte < 128 {
                return Some(n);
            }
        }
        None
    }

    /// Latitude and longitude inside the square, size, country, name.
    fn town(&mut self) -> Option<(f64, f64, u8, u8, &'static str)> {
        let mut degrees = || Some(f64::from(self.u16()?) / 65536.0);
        Some((degrees()?, degrees()?, self.u8()?, self.u8()?, self.text()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(lat: f64, lon: f64) -> String {
        town_at(lat, lon).map_or("-".into(), |t| format!("{} {}", t.name, t.province.unwrap_or(t.country)))
    }

    #[test]
    fn italian_towns_are_told_by_their_boundaries() {
        assert_eq!(name(43.7731, 11.2558), "Firenze FI");
        assert_eq!(name(43.3184, 11.3317), "Siena SI");
        assert_eq!(name(43.7230, 10.3966), "Pisa PI");
        // Nearer to the centre of Firenze than many of its own quarters.
        assert_eq!(name(43.7560, 11.1870), "Scandicci FI");
        assert_eq!(name(43.8065, 11.2925), "Fiesole FI");
        // In the hills, far from any centre.
        assert_eq!(name(43.0560, 11.6880), "Pienza SI");
        // The Italian name of a town with two.
        assert_eq!(name(46.4983, 11.3548), "Bolzano BZ");
        // The last island in the south.
        assert_eq!(name(35.5017, 12.6090), "Lampedusa e Linosa AG");
    }

    #[test]
    fn at_sea_the_nearest_coast_gives_the_name() {
        // In the harbour, then some km off the beach.
        assert_eq!(name(42.8150, 10.3300), "Portoferraio LI");
        assert_eq!(name(43.8600, 10.1800), "Viareggio LU");
        // In the middle of the Tyrrhenian Sea, and of the Atlantic.
        assert_eq!(name(40.2000, 11.6000), "-");
        assert_eq!(name(30.0, -45.0), "-");
    }

    #[test]
    fn abroad_the_nearest_town_gives_the_name() {
        assert_eq!(name(48.8584, 2.2945), "Paris FR");
        assert_eq!(name(40.7580, -73.9855), "New York City US");
        assert_eq!(name(-33.8568, 151.2153), "Sydney AU");
        // Small countries inside Italy, and towns across its borders.
        assert_eq!(name(41.9022, 12.4533), "Vatican City VA");
        assert_eq!(name(43.9364, 12.4477), "San Marino SM");
        assert_eq!(name(45.8390, 9.0310), "Chiasso CH");
        assert_eq!(name(43.7750, 7.5000), "Menton FR");
    }

    #[test]
    fn coordinates_that_are_not_on_earth_have_no_name() {
        for (lat, lon) in [(f64::NAN, 0.0), (91.0, 0.0), (0.0, 181.0), (0.0, f64::INFINITY)] {
            assert_eq!(town_at(lat, lon), None);
        }
        assert_eq!(name(90.0, 0.0), "-");
        assert_eq!(name(-90.0, 180.0), "-");
    }

    #[test]
    fn the_list_is_whole() {
        let list = List::parse(DATA).unwrap();
        assert_eq!(list.italy.provinces.len(), 110);
        assert!(list.italy.towns.len() > 7800);
        let rows = list.italy.rows.len() as i64 - 1;
        let mut seen = vec![false; list.italy.towns.len()];
        for row in 0..rows {
            list.italy.runs(row).for_each(|(_, _, town)| seen[town] = true);
        }
        assert!(seen.iter().all(|&s| s));
        let mut towns = Reader(list.world.towns);
        let mut count = 0;
        while let Some((.., country, _)) = towns.town() {
            assert!(usize::from(country) < list.world.countries.len());
            count += 1;
        }
        assert!(towns.0.is_empty() && count > 200_000);
    }
}
