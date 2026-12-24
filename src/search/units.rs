//! "10 km in miles", "72 f to c": a measure in another unit (pure).

use super::calc::shown;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Length,
    Weight,
    Volume,
    Speed,
    Data,
    Time,
    Heat,
}

/// Names, what it is written as, and how many of the kind's base unit it is.
type Unit = (&'static [&'static str], &'static str, Kind, f64);

const UNITS: &[Unit] = &[
    (&["mm", "millimetre", "millimetres", "millimeter", "millimeters"], "mm", Kind::Length, 0.001),
    (&["cm", "centimetre", "centimetres", "centimeter", "centimeters"], "cm", Kind::Length, 0.01),
    (&["m", "metre", "metres", "meter", "meters"], "m", Kind::Length, 1.0),
    (&["km", "kilometre", "kilometres", "kilometer", "kilometers", "kms"], "km", Kind::Length, 1000.0),
    (&["in", "inch", "inches", "\""], "in", Kind::Length, 0.0254),
    (&["ft", "foot", "feet"], "ft", Kind::Length, 0.3048),
    (&["yd", "yard", "yards"], "yd", Kind::Length, 0.9144),
    (&["mi", "mile", "miles"], "mi", Kind::Length, 1609.344),
    (&["mg", "milligram", "milligrams"], "mg", Kind::Weight, 1e-6),
    (&["g", "gram", "grams"], "g", Kind::Weight, 0.001),
    (&["kg", "kgs", "kilo", "kilos", "kilogram", "kilograms"], "kg", Kind::Weight, 1.0),
    (&["oz", "ounce", "ounces"], "oz", Kind::Weight, 0.028349523125),
    (&["lb", "lbs", "pound", "pounds"], "lb", Kind::Weight, 0.45359237),
    (&["ml", "millilitre", "millilitres", "milliliter", "milliliters"], "ml", Kind::Volume, 0.001),
    (&["l", "litre", "litres", "liter", "liters"], "l", Kind::Volume, 1.0),
    (&["cup", "cups"], "cups (US)", Kind::Volume, 0.2365882365),
    (&["gal", "gallon", "gallons"], "gal (US)", Kind::Volume, 3.785411784),
    (&["kmh", "km/h", "kph"], "km/h", Kind::Speed, 1.0 / 3.6),
    (&["mph"], "mph", Kind::Speed, 0.44704),
    (&["m/s"], "m/s", Kind::Speed, 1.0),
    (&["b", "byte", "bytes"], "B", Kind::Data, 1.0),
    (&["kb"], "KB", Kind::Data, 1024.0),
    (&["mb"], "MB", Kind::Data, 1_048_576.0),
    (&["gb"], "GB", Kind::Data, 1_073_741_824.0),
    (&["tb"], "TB", Kind::Data, 1_099_511_627_776.0),
    (&["s", "sec", "second", "seconds"], "s", Kind::Time, 1.0),
    (&["min", "mins", "minute", "minutes"], "min", Kind::Time, 60.0),
    (&["h", "hr", "hrs", "hour", "hours"], "h", Kind::Time, 3600.0),
    (&["day", "days"], "days", Kind::Time, 86_400.0),
    (&["week", "weeks"], "weeks", Kind::Time, 604_800.0),
    (&["c", "°c", "celsius"], "°C", Kind::Heat, 1.0),
    (&["f", "°f", "fahrenheit"], "°F", Kind::Heat, 5.0 / 9.0),
];

fn unit(name: &str) -> Option<&'static Unit> {
    UNITS.iter().find(|u| u.0.contains(&name))
}

/// The answer with its unit, and the number alone; `None` when `text` asks
/// for nothing of the kind.
pub fn convert(text: &str) -> Option<(String, String)> {
    let text = text.trim().to_lowercase();
    let (from, to) = [" in ", " to ", " as ", " = "].iter().find_map(|w| text.rsplit_once(w))?;
    let from = from.trim();
    let end = from.find(|c: char| !(c.is_ascii_digit() || "+-., ".contains(c)))?;
    let v: f64 = from[..end].trim().replace(',', ".").parse().ok()?;
    let (a, b) = (unit(from[end..].trim())?, unit(to.trim())?);
    if a.2 != b.2 || a.1 == b.1 {
        return None;
    }
    let out = if a.2 == Kind::Heat {
        if a.1 == "°C" { v * 9.0 / 5.0 + 32.0 } else { (v - 32.0) * 5.0 / 9.0 }
    } else {
        v * a.3 / b.3
    };
    let number = shown(rounded(out)?);
    Some((format!("{number} {}", b.1), number))
}

/// Seven figures are plenty, and hide the last ones' noise.
fn rounded(v: f64) -> Option<f64> {
    v.is_finite().then(|| format!("{v:.6e}").parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(t: &str) -> Option<String> {
        convert(t).map(|(s, _)| s)
    }

    #[test]
    fn measures_are_worked_out_in_another_unit() {
        assert_eq!(said("10 km in miles").as_deref(), Some("6.213712 mi"));
        assert_eq!(said("5 ft to cm").as_deref(), Some("152.4 cm"));
        assert_eq!(said("72 F to C").as_deref(), Some("22.22222 °C"));
        assert_eq!(said("-40 c in f").as_deref(), Some("-40 °F"));
        assert_eq!(said("1,5 kg in g").as_deref(), Some("1500 g"));
        assert_eq!(said("2gb in mb").as_deref(), Some("2048 MB"));
        assert_eq!(said("12 in in cm").as_deref(), Some("30.48 cm"));
        assert_eq!(convert("90 min to h").unwrap().1, "1.5");
    }

    #[test]
    fn other_words_are_no_measure() {
        for t in ["10 km", "10 km in kg", "how to c", "back to school", "10 in 20", "km in miles", "5 m to m", ""] {
            assert_eq!(said(t), None, "{t}");
        }
    }
}
