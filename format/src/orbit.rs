//! How a planet turns and goes round its star: a section of its own, so a game's sun keeps the
//! seasons the climate fields were made for.
//!
//! The planet turns about `+Y`, which is north, eastward as Earth does. Its orbit is a circle.
//! Where in its year a field's layers lie the field says itself.

use std::f64::consts::PI;
use std::io::{self, Read, Seek, Write};

use crate::bytes::{ByteReader, malformed};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};
use crate::read_at::{PositionedReader, ReadAt};

/// What the orbit's section is named.
pub const SECTION_NAME: &str = "orbit";

/// How many bytes the section's description takes: the three numbers of an [`Orbit`].
const DESCRIPTION_LEN: usize = 3 * size_of::<f64>();

/// How a planet turns and goes round its star.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    /// How far the axis the planet turns about leans from upright on its orbit.
    pub axial_tilt_rad: f64,
    /// How long the sun takes from noon to noon.
    pub day_s: f64,
    /// How long the planet takes round its star.
    pub year_s: f64,
}

impl Orbit {
    /// Earth's: a tilt of 23.44°, a day of 86,400 s and a year of 365.25 of them.
    pub const EARTH: Orbit = Orbit {
        axial_tilt_rad: 23.44 * PI / 180.0,
        day_s: 86_400.0,
        year_s: 365.25 * 86_400.0,
    };

    /// Refuses a number that is none, a tilt outside nought to a half turn, and a day or a year
    /// not over nought.
    pub fn validate(&self) -> io::Result<()> {
        if !(0.0..=PI).contains(&self.axial_tilt_rad) {
            return Err(malformed(
                "an orbit's tilt is not from nought to a half turn",
            ));
        }
        let is_duration = |seconds: f64| seconds.is_finite() && seconds > 0.0;
        if !is_duration(self.day_s) || !is_duration(self.year_s) {
            return Err(malformed("an orbit's day or year is no length of time"));
        }
        Ok(())
    }

    fn encode(&self) -> Vec<u8> {
        [self.axial_tilt_rad, self.day_s, self.year_s]
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect()
    }

    fn decode(description: &[u8]) -> io::Result<Orbit> {
        let mut rest = ByteReader(description);
        let orbit = Orbit {
            axial_tilt_rad: rest.f64()?,
            day_s: rest.f64()?,
            year_s: rest.f64()?,
        };
        if !rest.is_empty() {
            return Err(malformed("an orbit holds more than its three numbers"));
        }
        orbit.validate()?;
        Ok(orbit)
    }

    /// The orbit a file says, none where it says none.
    pub fn read_at(from: &impl ReadAt) -> io::Result<Option<Orbit>> {
        PlanetReader::open(PositionedReader::at_start(from)?)?.orbit()
    }
}

impl<W: Write> PlanetWriter<W> {
    /// Writes the planet's orbit, refusing one that [`Orbit::validate`] refuses and a second.
    pub fn write_orbit(&mut self, orbit: &Orbit) -> io::Result<()> {
        orbit.validate()?;
        self.begin_section(SECTION_NAME, SectionKind::Orbit, DESCRIPTION_LEN)?;
        self.end_section(orbit.encode())
    }
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The orbit the file says, none where it says none, refusing a section of that name that
    /// is no orbit.
    pub fn orbit(&self) -> io::Result<Option<Orbit>> {
        let Some(entry) = self.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Orbit {
            return Err(malformed("a section named orbit that is no orbit"));
        }
        Orbit::decode(entry.description()).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::planet::tests::header;

    fn file_with(orbit: Option<&Orbit>) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        if let Some(orbit) = orbit {
            writer.write_orbit(orbit).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn an_orbit_reads_back_as_written_and_a_file_without_one_has_none() {
        let orbit = Orbit {
            axial_tilt_rad: 0.3,
            day_s: 40_000.0,
            year_s: 9.0e6,
        };
        assert_eq!(
            Orbit::read_at(&file_with(Some(&orbit))).unwrap(),
            Some(orbit)
        );
        assert_eq!(Orbit::read_at(&file_with(None)).unwrap(), None);
    }

    #[test]
    fn an_orbit_that_could_not_be_is_refused_by_the_writer_and_the_reader() {
        let not_orbits = [
            Orbit {
                axial_tilt_rad: -0.1,
                ..Orbit::EARTH
            },
            Orbit {
                axial_tilt_rad: f64::NAN,
                ..Orbit::EARTH
            },
            Orbit {
                day_s: 0.0,
                ..Orbit::EARTH
            },
            Orbit {
                year_s: f64::INFINITY,
                ..Orbit::EARTH
            },
        ];
        for orbit in not_orbits {
            let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
            assert!(writer.write_orbit(&orbit).is_err(), "{orbit:?} written");
            assert!(Orbit::decode(&orbit.encode()).is_err(), "{orbit:?} read");
        }
        Orbit::EARTH.validate().unwrap();
    }

    #[test]
    fn a_second_orbit_and_a_section_named_orbit_of_another_kind_are_refused() {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer.write_orbit(&Orbit::EARTH).unwrap();
        assert!(writer.write_orbit(&Orbit::EARTH).is_err());

        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Other(200), 0)
            .unwrap();
        writer.end_section(Vec::new()).unwrap();
        let file = writer.finish().unwrap().into_inner();
        assert!(Orbit::read_at(&file).is_err());
    }
}
