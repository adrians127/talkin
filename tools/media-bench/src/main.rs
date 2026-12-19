//! Offline measurement tools. Audio files stay on the test machine.
use anyhow::{bail, ensure, Context, Result};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

const RATE: u32 = 48_000;
const COUNT: u32 = 30;

fn stimulus() -> Result<()> {
    std::fs::create_dir_all("target")?;
    let path = "target/talkin-pulses.wav";
    let mut wav = WavWriter::create(
        path,
        WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        },
    )?;
    for n in 0..RATE * (COUNT + 1) {
        let i = n % RATE;
        // A 20 ms, 1 kHz burst once per second after one second of silence.
        let amplitude = if n >= RATE && i < 960 {
            8000. * (std::f32::consts::TAU * i as f32 / 48.).sin()
        } else {
            0.
        };
        wav.write_sample(amplitude as i16)?;
    }
    wav.finalize()?;
    println!("Wrote {path}. Record the reference on the left and receiver output on the right. Run pnpm bench:audio path/to/stereo.wav.");
    Ok(())
}

fn onsets(samples: &[i16], rate: usize) -> Result<Vec<usize>> {
    let peak = samples
        .iter()
        .map(|s| s.unsigned_abs())
        .max()
        .context("Empty channel")?;
    ensure!(peak > 128, "Missing signal. Check recording levels.");
    let mut next = 0;
    let mut events = Vec::new();
    for (i, s) in samples.iter().enumerate() {
        if i >= next && s.unsigned_abs() >= peak / 4 {
            events.push(i);
            next = i + rate / 2;
        }
    }
    Ok(events)
}

fn latency(left: &[i16], right: &[i16], rate: usize) -> Result<Vec<f64>> {
    let reference = onsets(left, rate)?;
    let received = onsets(right, rate)?;
    ensure!(reference.len()==COUNT as usize && received.len()==reference.len(),
        "Expected {COUNT} isolated pulses per channel, detected {} and {}. Check for noise, clipping or dropouts.",reference.len(),received.len());
    let mut delays = Vec::new();
    for (start, end) in reference.into_iter().zip(received) {
        ensure!(
            end > start && end - start < rate / 2,
            "Unpaired pulse or reversed channels"
        );
        delays.push((end - start) as f64 * 1000. / rate as f64);
    }
    delays.sort_by(f64::total_cmp);
    Ok(delays)
}

fn analyze(path: String) -> Result<()> {
    let mut wav = WavReader::open(path)?;
    let spec = wav.spec();
    ensure!(
        spec.channels == 2
            && spec.sample_format == SampleFormat::Int
            && spec.bits_per_sample == 16
            && spec.sample_rate == RATE,
        "Use a stereo 48 kHz 16-bit PCM WAV file"
    );
    ensure!(
        wav.duration() <= RATE * 120,
        "Trim the test to two minutes or less"
    );
    let samples = wav.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
    let (frames, remainder) = samples.as_chunks::<2>();
    ensure!(remainder.is_empty(), "Incomplete stereo frame");
    let (left, right): (Vec<_>, Vec<_>) = frames.iter().map(|&[l, r]| (l, r)).unzip();
    let values = latency(&left, &right, RATE as usize)?;
    let n = values.len();
    let median = (values[n / 2 - 1] + values[n / 2]) / 2.;
    let p95 = values[(n * 95).div_ceil(100) - 1];
    println!(
        "{}",
        serde_json::json!({"pulses":n,"medianMs":median,"p95Ms":p95,"withinTarget":median<=80. && p95<=120.,"sortedMs":values})
    );
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("audio") => match args.next() {
            Some(path) => analyze(path),
            None => stimulus(),
        },
        Some("video") => {
            for codec in talkin_platform::capabilities() {
                println!("{codec}");
            }
            println!("The OS probe does not establish WebRTC acceleration. Check the active encoder and decoder in the loopback report.");
            Ok(())
        }
        _ => bail!("Expected audio [recording.wav] or video"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measures_delay_and_rejects_missed_pulses() {
        let mut a = vec![0; 31000];
        let mut b = a.clone();
        for n in 1..=30 {
            a[n * 1000] = 10000;
            b[n * 1000 + 60] = -5000;
        }
        assert_eq!(latency(&a, &b, 1000).unwrap(), vec![60.; 30]);
        assert!(latency(&b, &a, 1000).is_err());
        b[1060] = 0;
        assert!(latency(&a, &b, 1000).is_err());
        assert!(onsets(&[0; 1000], 1000).is_err());
    }
}
