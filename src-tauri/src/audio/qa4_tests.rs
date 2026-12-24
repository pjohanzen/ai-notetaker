//! Phase 4 QA-1 adversarial tests for the speaker-bleed gate (#6).
//! Run with `-- --nocapture` to print exact residual echo energy and speech loss numbers.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use crate::contracts::STT_SAMPLE_RATE_HZ;

use super::dsp::{BLEED_BLOCK_SAMPLES, BleedGate, BleedGateConfig};

const RATE: usize = STT_SAMPLE_RATE_HZ as usize;
const BLOCK: usize = BLEED_BLOCK_SAMPLES;
const ROOM: f64 = 0.0006;

struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }
    fn signed(&mut self) -> f64 {
        self.unit() * 2.0 - 1.0
    }
    fn between(&mut self, lo: f64, hi: f64) -> f64 {
        lo + self.unit() * (hi - lo)
    }
}

fn synth_speech(seed: u64, len: usize, rms: f64) -> Vec<f64> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        let syl = (rng.between(100.0, 250.0) / 1000.0 * RATE as f64) as usize;
        let peak = rms * 6.0_f64.sqrt() * rng.between(0.6, 1.3);
        for i in 0..syl {
            let env = (std::f64::consts::PI * i as f64 / syl as f64).sin();
            out.push(rng.signed() * env * peak);
        }
        let pause = (rng.between(30.0, 150.0) / 1000.0 * RATE as f64) as usize;
        out.extend(std::iter::repeat_n(0.0, pause));
    }
    out.truncate(len);
    out
}

fn echo_of(others: &[f64], lag_ms: usize, coupling: f64) -> Vec<f64> {
    let lag = lag_ms * RATE / 1000;
    let at = |i: usize, d: usize| i.checked_sub(d).map_or(0.0, |j| others[j]);
    (0..others.len())
        .map(|i| coupling * (at(i, lag) + 0.2 * at(i, lag + 272) + 0.1 * at(i, lag + 656)))
        .collect()
}

fn to_pcm(sig: &[f64]) -> Vec<i16> {
    sig.iter()
        .map(|s| (s * 32_767.0).clamp(-32_768.0, 32_767.0).round() as i16)
        .collect()
}

fn mic_sum(parts: &[&[f64]], seed: u64) -> Vec<i16> {
    let mut rng = Rng(seed | 1);
    let len = parts[0].len();
    to_pcm(
        &(0..len)
            .map(|i| parts.iter().map(|p| p[i]).sum::<f64>() + rng.signed() * ROOM)
            .collect::<Vec<_>>(),
    )
}

fn energy(samples: &[i16]) -> f64 {
    samples.iter().map(|&s| f64::from(s).powi(2)).sum()
}

fn energy_f64(samples: &[f64]) -> f64 {
    samples.iter().map(|s| s * s).sum()
}

fn pct(num: f64, den: f64) -> f64 {
    if den <= 0.0 { 0.0 } else { 100.0 * num / den }
}

fn db(num: f64, den: f64) -> f64 {
    10.0 * (num.max(1e-9) / den.max(1e-9)).log10()
}

fn run_gate(others: &[i16], mic: &[i16], on: bool) -> Vec<i16> {
    let enabled = Arc::new(AtomicBool::new(on));
    let mut gate = BleedGate::new(BleedGateConfig::default(), enabled);
    let mut out = Vec::with_capacity(mic.len());
    for (i, (o, m)) in others.chunks(BLOCK).zip(mic.chunks(BLOCK)).enumerate() {
        let pos = (i * BLOCK) as i64;
        gate.push_others(pos, o);
        gate.push_mic(pos, m, &mut out);
    }
    gate.flush(&mut out);
    out
}

fn measure_me_loss(mic: &[i16], out: &[i16], user: &[f64], from: usize) -> (f64, f64) {
    let (mut me_in, mut me_out) = (0.0, 0.0);
    for start in (from..mic.len().saturating_sub(BLOCK)).step_by(BLOCK) {
        let u_rms = (energy_f64(&user[start..start + BLOCK]) / BLOCK as f64).sqrt();
        if u_rms > 0.01 {
            me_in += energy(&mic[start..start + BLOCK]);
            me_out += energy(&out[start..start + BLOCK]);
        }
    }
    let loss_pct = pct((me_in - me_out).max(0.0), me_in);
    let gain_db = db(me_out, me_in);
    (loss_pct, gain_db)
}

#[test]
fn qa4_bleed_gate_quantitative_report() {
    // 1. Pure echo at 10, 40, 100 ms lags and varied levels.
    for lag_ms in [10, 40, 100] {
        for coupling in [0.15, 0.5, 1.5] {
            let others = synth_speech(1000 + lag_ms as u64, 10 * RATE, 0.08);
            let mic = mic_sum(&[&echo_of(&others, lag_ms, coupling)], 42);
            let out = run_gate(&to_pcm(&others), &mic, true);
            assert_eq!(out.len(), mic.len());
            let from = 3 * RATE;
            let rem_pct = pct(energy(&out[from..]), energy(&mic[from..]));
            let supp_db = db(energy(&mic[from..]), energy(&out[from..]));
            eprintln!(
                "QA-1 #6 pure_echo lag={lag_ms}ms coupling={coupling}: remaining={rem_pct:.3}% ({supp_db:.1} dB down)"
            );
            assert!(
                supp_db >= 20.0,
                "pure echo lag={lag_ms} c={coupling}: {supp_db:.1} dB"
            );
        }
    }

    // 2. Double-talk: Me 6 dB above echo (after 4 s warmup).
    let others = synth_speech(2001, 12 * RATE, 0.06);
    let echoed = echo_of(&others, 40, 0.8);
    let mut user = synth_speech(2002, 12 * RATE, 0.06 * 0.8 * 2.0);
    user[..4 * RATE].fill(0.0);
    let mic = mic_sum(&[&echoed, &user], 99);
    let out = run_gate(&to_pcm(&others), &mic, true);
    let (loss_pct, gain_db) = measure_me_loss(&mic, &out, &user, 4 * RATE);
    eprintln!("QA-1 #6 double_talk(+6dB): me_speech_lost={loss_pct:.2}% ({gain_db:.2} dB)");
    assert!(loss_pct < 15.0);

    // 3. Only Me (Others silent) and gate Off: bit-exact.
    let solo = mic_sum(&[&synth_speech(3001, 6 * RATE, 0.05)], 7);
    let silent = vec![0_i16; solo.len()];
    assert_eq!(run_gate(&silent, &solo, true), solo);
    assert_eq!(run_gate(&to_pcm(&others), &mic, false), mic);
    eprintln!("QA-1 #6 solo_me & off: bit-exact (0.00% lost)");

    // 4. Only Others (echo-only for entire 10s, including warmup).
    let o_only = synth_speech(4001, 10 * RATE, 0.08);
    let m_only = mic_sum(&[&echo_of(&o_only, 40, 0.7)], 13);
    let out_only = run_gate(&to_pcm(&o_only), &m_only, true);
    let total_rem = pct(energy(&out_only), energy(&m_only));
    let post_rem = pct(energy(&out_only[3 * RATE..]), energy(&m_only[3 * RATE..]));
    eprintln!(
        "QA-1 #6 only_others: total_remaining={total_rem:.2}%, post_3s_remaining={post_rem:.3}%"
    );

    // 5. Me quieter than echo (-6 dB relative to echo) — measures speech loss honestly!
    let o_q = synth_speech(5001, 12 * RATE, 0.08);
    let e_q = echo_of(&o_q, 40, 1.0);
    let mut u_q = synth_speech(5002, 12 * RATE, 0.04); // 0.5x echo RMS (-6 dB)
    u_q[..4 * RATE].fill(0.0);
    let m_q = mic_sum(&[&e_q, &u_q], 17);
    let out_q = run_gate(&to_pcm(&o_q), &m_q, true);
    let (loss_q, gain_q) = measure_me_loss(&m_q, &out_q, &u_q, 4 * RATE);
    eprintln!("QA-1 #6 me_quieter_than_echo(-6dB): me_speech_lost={loss_q:.2}% ({gain_q:.2} dB)");

    // 6. Switch to headphones mid-call (without reset_echo_path): Others still plays, echo drops to 0.
    let o_hp = synth_speech(6001, 14 * RATE, 0.08);
    let mut e_hp = echo_of(&o_hp, 40, 0.8);
    e_hp[5 * RATE..].fill(0.0); // Put headphones on at 5 s.
    let mut u_hp = synth_speech(6002, 14 * RATE, 0.04);
    u_hp[..5 * RATE].fill(0.0);
    let m_hp = mic_sum(&[&e_hp, &u_hp], 21);
    let out_hp = run_gate(&to_pcm(&o_hp), &m_hp, true);
    let (loss_hp_all, gain_hp_all) = measure_me_loss(&m_hp, &out_hp, &u_hp, 5 * RATE);
    let (loss_hp_late, gain_hp_late) = measure_me_loss(&m_hp, &out_hp, &u_hp, 8 * RATE);
    eprintln!(
        "QA-1 #6 headphones_mid_call_no_reset: from_5s_lost={loss_hp_all:.2}% ({gain_hp_all:.2} dB), from_8s_lost={loss_hp_late:.2}% ({gain_hp_late:.2} dB)"
    );

    // 7. Odd block sizes & toggle flipped mid-call & one track stops sending.
    let enabled = Arc::new(AtomicBool::new(true));
    let mut gate = BleedGate::new(BleedGateConfig::default(), Arc::clone(&enabled));
    let odd_sizes = [1, 7, 13, 63, 159, 160, 161, 333, 500];
    let o_odd = to_pcm(&synth_speech(7001, 8 * RATE, 0.07));
    let m_odd = mic_sum(
        &[&echo_of(&synth_speech(7001, 8 * RATE, 0.07), 40, 0.6)],
        29,
    );
    let mut out_odd = Vec::with_capacity(m_odd.len());
    let mut at = 0;
    let mut step = 0;
    while at < m_odd.len() {
        let len = odd_sizes[step % odd_sizes.len()].min(m_odd.len() - at);
        if step == 50 {
            enabled.store(false, Ordering::Relaxed);
        } else if step == 100 {
            enabled.store(true, Ordering::Relaxed);
        }
        // Others stops sending after 4 s.
        if at < 4 * RATE {
            gate.push_others(at as i64, &o_odd[at..at + len]);
        }
        gate.push_mic(at as i64, &m_odd[at..at + len], &mut out_odd);
        at += len;
        step += 1;
    }
    gate.flush(&mut out_odd);
    assert_eq!(
        out_odd.len(),
        m_odd.len(),
        "odd blocks lost/duplicated samples"
    );
    eprintln!(
        "QA-1 #6 odd_blocks+mid_toggle+others_stops: exact sample count {}",
        out_odd.len()
    );
}
