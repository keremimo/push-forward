//! sin, cos, atan2 and hypot as Go 1.27.5 has them for amd64: std gives another last bit on each
//! system, and that can be another pixel. Go's build for the Push never joins multiply and add.
//! Rust never does by itself.
//!
//! From Go, src/math/{sin,atan,atan2}.go and hypot_amd64.s:
//!
//! Copyright 2009, 2010 (hypot), 2011 (sin) The Go Authors.
//!
//! Redistribution and use in source and binary forms, with or without modification, are permitted
//! provided that the following conditions are met:
//!
//! * Redistributions of source code must retain the above copyright notice, this list of conditions
//!   and the following disclaimer.
//! * Redistributions in binary form must reproduce the above copyright notice, this list of
//!   conditions and the following disclaimer in the documentation and/or other materials provided
//!   with the distribution.
//! * Neither the name of Google LLC nor the names of its contributors may be used to endorse or
//!   promote products derived from this software without specific prior written permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR
//! IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND
//! FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR
//! CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
//! DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
//! DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER
//! IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT
//! OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
//!
//! The formulas are from the Cephes Mathematical Library 2.8, copyright 1984, 1987, 1989, 1992, 2000
//! by Stephen L. Moshier: "may be used freely but it comes with no support or guarantee".

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

// The numbers as they stand in Go's source, also the digits that do not count
#[allow(clippy::excessive_precision)]
const SIN: [f64; 6] = [
    1.58962301576546568060e-10,
    -2.50507477628578072866e-8,
    2.75573136213857245213e-6,
    -1.98412698295895385996e-4,
    8.33333333332211858878e-3,
    -1.66666666666666307295e-1,
];
#[allow(clippy::excessive_precision)]
const COS: [f64; 6] = [
    -1.13585365213876817300e-11,
    2.08757008419747316778e-9,
    -2.75573141792967388112e-7,
    2.48015872888517045348e-5,
    -1.38888888888730564116e-3,
    4.16666666666665929218e-2,
];

/// Part of the circle (0 to 7), and the rest of the angle. Only up to 2^29: a knob needs 2 pi.
fn reduce(x: f64) -> (u64, f64) {
    // pi/4 in three parts
    #[allow(clippy::excessive_precision)]
    const PI4: [f64; 3] = [
        7.85398125648498535156e-1,
        3.77489470793079817668e-8,
        2.69515142907905952645e-15,
    ];
    let mut j = (x * (4.0 / PI)) as u64;
    j += j & 1;
    let y = j as f64;
    (j & 7, ((x - y * PI4[0]) - y * PI4[1]) - y * PI4[2])
}

fn sin_part(z: f64) -> f64 {
    let zz = z * z;
    let [a, b, c, d, e, f] = SIN;
    z + z * zz * (((((a * zz + b) * zz + c) * zz + d) * zz + e) * zz + f)
}

fn cos_part(z: f64) -> f64 {
    let zz = z * z;
    let [a, b, c, d, e, f] = COS;
    1.0 - 0.5 * zz + zz * zz * (((((a * zz + b) * zz + c) * zz + d) * zz + e) * zz + f)
}

/// For |x| below 2^29.
pub fn sin(x: f64) -> f64 {
    if x == 0.0 || x.is_nan() {
        return x;
    }
    let (j, z) = reduce(x.abs());
    let y = if matches!(j & 3, 1 | 2) {
        cos_part(z)
    } else {
        sin_part(z)
    };
    if (x < 0.0) != (j > 3) { -y } else { y }
}

/// For |x| below 2^29.
pub fn cos(x: f64) -> f64 {
    let (j, z) = reduce(x.abs());
    let y = if matches!(j & 3, 1 | 2) {
        sin_part(z)
    } else {
        cos_part(z)
    };
    if (j > 3) != (j & 3 > 1) { -y } else { y }
}

/// 0 to 0.66.
#[allow(clippy::excessive_precision)]
fn xatan(x: f64) -> f64 {
    const P: [f64; 5] = [
        -8.750608600031904122785e-01,
        -1.615753718733365076637e+01,
        -7.500855792314704667340e+01,
        -1.228866684490136173410e+02,
        -6.485021904942025371773e+01,
    ];
    const Q: [f64; 5] = [
        2.485846490142306297962e+01,
        1.650270098316988542046e+02,
        4.328810604912902668951e+02,
        4.853903996359136964868e+02,
        1.945506571482613964425e+02,
    ];
    let z = x * x;
    let z = z * ((((P[0] * z + P[1]) * z + P[2]) * z + P[3]) * z + P[4])
        / (((((z + Q[0]) * z + Q[1]) * z + Q[2]) * z + Q[3]) * z + Q[4]);
    x * z + x
}

/// x above 0.
#[allow(clippy::excessive_precision)]
fn satan(x: f64) -> f64 {
    const MORE: f64 = 6.123233995736765886130e-17;
    const TAN_3_PI_8: f64 = 2.41421356237309504880;
    if x <= 0.66 {
        xatan(x)
    } else if x > TAN_3_PI_8 {
        FRAC_PI_2 - xatan(1.0 / x) + MORE
    } else {
        FRAC_PI_4 + xatan((x - 1.0) / (x + 1.0)) + 0.5 * MORE
    }
}

/// Not for infinite numbers: pixels have none.
pub fn atan2(y: f64, x: f64) -> f64 {
    if y == 0.0 {
        return if x.is_sign_positive() {
            0.0f64.copysign(y)
        } else {
            PI.copysign(y)
        };
    }
    if x == 0.0 {
        return FRAC_PI_2.copysign(y);
    }
    let t = y / x;
    let q = if t == 0.0 {
        t
    } else if t > 0.0 {
        satan(t)
    } else {
        -satan(-t)
    };
    match (x < 0.0, q <= 0.0) {
        (false, _) => q,
        (true, true) => q + PI,
        (true, false) => q - PI,
    }
}

/// Not for infinite numbers.
pub fn hypot(p: f64, q: f64) -> f64 {
    let (p, q) = (p.abs(), q.abs());
    let (p, q) = if p < q { (q, p) } else { (p, q) };
    if p == 0.0 {
        return 0.0;
    }
    let q = q / p;
    p * (1.0 + q * q).sqrt()
}
