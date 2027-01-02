// SPDX-License-Identifier: GPL-3.0-or-later
//! Squish (#1881), the APPROXIMATE route: a surface or an open mesh laid flat with as
//! little change of length as possible.
//!
//! The flat shape minimises, over the whole area, how far its two principal length ratios
//! are from 1 (1 and 1 is an isometry). A ratio above 1 is a stretch, below 1 a
//! compression. While both are wanted, a change of area counts [`AREA`] times as much as a
//! change of length; else the one that is not wanted counts [`STIFF`] times as much. For a
//! surface the unknowns are the control points of a planar degree-3 surface over the
//! SOURCE's own parameters, so a place on the source is the same (u, v) on the flat one;
//! for a mesh they are its vertices. Both are the same sum over small pieces, each with
//! its area and the gradient of every unknown that moves it.
//!
//! `approx` by necessity: only a developable shape has an exact flat image (those go
//! through UnrollSrf's exact code first). What the flat shape is off by is MEASURED on
//! the result and returned, never hidden. OURS: the energy, the solver, the grid.
use crate::smash::{edges, valid, Eval};
use crate::srf_extend::Surface;

type P3 = [f64; 3];
type P2 = [f64; 2];

/// How much more an unwanted stretch or compression counts.
pub const STIFF: f64 = 100.0;
/// How much more a change of area counts than one of length.
pub const AREA: f64 = 100.0;
/// Pieces per direction a surface is solved on (more where it has more spans).
const PIECES: usize = 16;
const MOST_PIECES: usize = 96;
/// The most mesh vertices taken.
pub const MOST_VERTICES: usize = 100_000;
const STEPS: usize = 200;
const GAUSS: [(f64, f64); 3] = [
    (-0.774_596_669_241_483_4, 5.0 / 9.0),
    (0.0, 8.0 / 9.0),
    (0.774_596_669_241_483_4, 5.0 / 9.0),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub stretchable: bool,
    pub compressible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Data openNURBS would not accept.
    Invalid,
    /// More spans or vertices than the solve takes.
    TooLarge,
    /// A mesh without a border.
    Closed,
    /// A mesh in several pieces.
    Apart,
    /// A mesh edge with more than two faces, or neighbours facing opposite ways.
    NotManifold,
    /// A mesh with a handle (a torus with a hole in it).
    Handle,
    /// The solve ended with a part turned over.
    Folded,
}

/// What the flat shape is off by, measured on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distortion {
    pub area_before: f64,
    pub area_after: f64,
    /// The largest change of a border edge's length, and that edge's length before.
    pub edge_change: f64,
    pub edge_length: f64,
    /// The largest stretch and the largest compression anywhere, as parts of 1.
    pub stretch: f64,
    pub compression: f64,
}

impl Distortion {
    pub fn area_error(&self) -> f64 {
        (self.area_after - self.area_before).abs() / self.area_before.max(f64::MIN_POSITIVE)
    }

    pub fn edge_error(&self) -> f64 {
        self.edge_change / self.edge_length.max(f64::MIN_POSITIVE)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlatSurface {
    /// On the world XY plane, over the source's own (u, v).
    pub surface: Surface,
    pub off: Distortion,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlatMesh {
    /// One point per input vertex.
    pub points: Vec<P2>,
    pub off: Distortion,
}

/// The sum to minimise: pieces of area `w`, each moved by the unknowns `at[from..to]`,
/// whose gradients are taken in an orthonormal frame of the source there.
#[derive(Default)]
struct Pieces {
    w: Vec<f64>,
    end: Vec<usize>,
    at: Vec<(usize, P2)>,
}

/// What a change of length and of area costs.
#[derive(Clone, Copy)]
struct Cost {
    stretch: f64,
    compression: f64,
    area: f64,
}

impl Cost {
    fn of(o: Options) -> Self {
        let weight = |wanted: bool| if wanted { 1.0 } else { STIFF };
        Cost {
            stretch: weight(o.stretchable),
            compression: weight(o.compressible),
            area: if o.stretchable == o.compressible {
                AREA
            } else {
                0.0
            },
        }
    }

    fn length(&self, ratio: f64) -> f64 {
        if ratio > 1.0 {
            self.stretch
        } else {
            self.compression
        }
    }
}

/// One piece's second-order model (never negative) in the coordinates
/// `((a+d)/2, (a-d)/2, (b+c)/2, (c-b)/2)` of its 2 x 2 map `[a b; c d]`.
struct Model {
    grad: [f64; 4],
    bend: [[f64; 4]; 4],
}

impl Pieces {
    fn push(&mut self, w: f64, moved_by: impl IntoIterator<Item = (usize, P2)>) {
        self.w.push(w);
        self.at.extend(moved_by);
        self.end.push(self.at.len());
    }

    fn range(&self, k: usize) -> &[(usize, P2)] {
        let from = if k == 0 { 0 } else { self.end[k - 1] };
        &self.at[from..self.end[k]]
    }

    /// Piece `k`'s map in the coordinates of [`Model`].
    fn map(&self, k: usize, p: &[P2]) -> [f64; 4] {
        let mut m = [0.0; 4];
        for &(i, g) in self.range(k) {
            m[0] += p[i][0] * g[0];
            m[1] += p[i][0] * g[1];
            m[2] += p[i][1] * g[0];
            m[3] += p[i][1] * g[1];
        }
        let [a, b, c, d] = m;
        [0.5 * (a + d), 0.5 * (a - d), 0.5 * (b + c), 0.5 * (c - b)]
    }

    /// The two length ratios of a map; the smaller is negative where it is turned over.
    fn ratios(m: [f64; 4]) -> [f64; 2] {
        let q = (m[0] * m[0] + m[3] * m[3]).sqrt();
        let r = (m[1] * m[1] + m[2] * m[2]).sqrt();
        [q + r, q - r]
    }

    fn energy(&self, p: &[P2], cost: Cost) -> f64 {
        (0..self.w.len())
            .map(|k| {
                let [s, t] = Self::ratios(self.map(k, p));
                let (ds, dt, da) = (s - 1.0, t - 1.0, s * t - 1.0);
                0.5 * self.w[k]
                    * (cost.length(s) * ds * ds + cost.length(t) * dt * dt + cost.area * da * da)
            })
            .sum()
    }

    fn model(&self, k: usize, p: &[P2], cost: Cost) -> Model {
        let m = self.map(k, p);
        let q = (m[0] * m[0] + m[3] * m[3]).sqrt();
        let r = (m[1] * m[1] + m[2] * m[2]).sqrt();
        let (s, t) = (q + r, q - r);
        let (ws, wt) = (self.w[k] * cost.length(s), self.w[k] * cost.length(t));
        let wa = self.w[k] * cost.area;
        let (ds, dt, da) = (ws * (s - 1.0), wt * (t - 1.0), wa * (s * t - 1.0));
        let unit = |x: f64, y: f64, l: f64| {
            if l > 1e-12 {
                (x / l, y / l)
            } else {
                (1.0, 0.0)
            }
        };
        let ((eq, hq), (fr, gr)) = (unit(m[0], m[3], q), unit(m[1], m[2], r));
        // Turning the map, and turning its principal directions. The second has the limit
        // ws + wt where the two ratios meet.
        let turn = ((ds + dt) / q.max(1e-12)).max(0.0);
        let spin = if r > 1e-9 {
            ((ds - dt) / r).max(0.0)
        } else {
            ws + wt
        };
        let grow = [2.0 * m[0], -2.0 * m[1], -2.0 * m[2], 2.0 * m[3]];
        let mut bend = [[0.0; 4]; 4];
        for (d, c) in [
            ([eq, fr, gr, hq], ws),
            ([eq, -fr, -gr, hq], wt),
            ([-hq, 0.0, 0.0, eq], turn),
            ([0.0, -gr, fr, 0.0], spin),
            (grow, wa),
        ] {
            for i in 0..4 {
                for j in 0..4 {
                    bend[i][j] += c * d[i] * d[j];
                }
            }
        }
        for i in if da > 0.0 { [0, 3] } else { [1, 2] } {
            bend[i][i] += 2.0 * da.abs();
        }
        Model {
            grad: [
                (ds + dt) * eq + da * grow[0],
                (ds - dt) * fr + da * grow[1],
                (ds - dt) * gr + da * grow[2],
                (ds + dt) * hq + da * grow[3],
            ],
            bend,
        }
    }

    /// Adds the unknowns' share of a covector given in the coordinates of [`Model`].
    fn scatter(&self, k: usize, v: [f64; 4], out: &mut [P2]) {
        let (a, d) = (0.5 * (v[0] + v[1]), 0.5 * (v[0] - v[1]));
        let (b, c) = (0.5 * (v[2] - v[3]), 0.5 * (v[2] + v[3]));
        for &(i, g) in self.range(k) {
            out[i][0] += a * g[0] + b * g[1];
            out[i][1] += c * g[0] + d * g[1];
        }
    }

    /// The largest stretch and compression, and whether a part is turned over.
    fn extremes(&self, p: &[P2]) -> (f64, f64, bool) {
        let (mut stretch, mut compression, mut folded) = (0.0_f64, 0.0_f64, false);
        for k in 0..self.w.len() {
            let [s, t] = Self::ratios(self.map(k, p));
            stretch = stretch.max(s - 1.0);
            compression = compression.max(1.0 - t);
            folded |= t <= 0.0;
        }
        (stretch, compression, folded)
    }

    /// Moves `p` to the least energy near it: Newton steps on the models above, each
    /// solved by conjugate gradients, damped until the energy falls.
    fn settle(&self, p: &mut Vec<P2>, o: Options) {
        let cost = Cost::of(o);
        let n = p.len();
        let total: f64 = self.w.iter().sum();
        let mut energy = self.energy(p, cost);
        let mut damping = 1e-6;
        let mut still = 0;
        for _ in 0..STEPS {
            if energy <= 1e-22 * total {
                break;
            }
            let models: Vec<Model> = (0..self.w.len()).map(|k| self.model(k, p, cost)).collect();
            let mut grad = vec![[0.0; 2]; n];
            let mut diag = vec![[0.0_f64; 2]; n];
            for (k, m) in models.iter().enumerate() {
                self.scatter(k, m.grad, &mut grad);
                for &(i, g) in self.range(k) {
                    // How x and y of this unknown move the piece's four coordinates.
                    let by = [[g[0], g[0], g[1], -g[1]], [g[1], -g[1], g[0], g[0]]];
                    for (c, d) in by.iter().enumerate() {
                        diag[i][c] += 0.25
                            * (0..4)
                                .map(|a| d[a] * (0..4).map(|b| m.bend[a][b] * d[b]).sum::<f64>())
                                .sum::<f64>();
                    }
                }
            }
            let floor = diag.iter().flatten().fold(0.0_f64, |m, v| m.max(*v)) * 1e-12;
            for d in diag.iter_mut().flatten() {
                *d = d.max(floor).max(f64::MIN_POSITIVE);
            }
            let mut moved = false;
            for _ in 0..12 {
                let step = self.solve(&models, &grad, &diag, damping);
                let next: Vec<P2> = p
                    .iter()
                    .zip(&step)
                    .map(|(a, b)| [a[0] + b[0], a[1] + b[1]])
                    .collect();
                let e = self.energy(&next, cost);
                if e < energy {
                    still = if energy - e < 1e-7 * energy {
                        still + 1
                    } else {
                        0
                    };
                    (*p, energy, moved) = (next, e, true);
                    damping = (damping * 0.1).max(1e-10);
                    break;
                }
                damping = (damping * 10.0).max(1e-6);
            }
            if !moved || still >= 2 {
                break;
            }
        }
    }

    /// Conjugate gradients on the damped model; the step that lowers it.
    fn solve(&self, models: &[Model], grad: &[P2], diag: &[P2], damping: f64) -> Vec<P2> {
        let n = grad.len();
        let dot = |a: &[P2], b: &[P2]| -> f64 {
            a.iter()
                .zip(b)
                .map(|(x, y)| x[0] * y[0] + x[1] * y[1])
                .sum()
        };
        let scaled = |r: &[P2]| -> Vec<P2> {
            r.iter()
                .zip(diag)
                .map(|(r, d)| [r[0] / d[0], r[1] / d[1]])
                .collect()
        };
        let mut x = vec![[0.0; 2]; n];
        let mut r: Vec<P2> = grad.iter().map(|g| [-g[0], -g[1]]).collect();
        let mut z = scaled(&r);
        let mut dir = z.clone();
        let mut rz = dot(&r, &z);
        let goal = rz * 1e-6;
        for _ in 0..(2 * n).clamp(50, 2000) {
            if rz <= goal || rz <= 0.0 {
                break;
            }
            let mut h: Vec<P2> = dir
                .iter()
                .zip(diag)
                .map(|(v, d)| [damping * d[0] * v[0], damping * d[1] * v[1]])
                .collect();
            for (k, m) in models.iter().enumerate() {
                let v = self.map(k, &dir);
                let out = m.bend.map(|row| (0..4).map(|i| row[i] * v[i]).sum::<f64>());
                self.scatter(k, out, &mut h);
            }
            let bend = dot(&dir, &h);
            if bend.is_nan() || bend <= 0.0 {
                break;
            }
            let a = rz / bend;
            for i in 0..n {
                for c in 0..2 {
                    x[i][c] += a * dir[i][c];
                    r[i][c] -= a * h[i][c];
                }
            }
            z = scaled(&r);
            let next = dot(&r, &z);
            let b = next / rz;
            rz = next;
            for (d, z) in dir.iter_mut().zip(&z) {
                *d = [z[0] + b * d[0], z[1] + b * d[1]];
            }
        }
        x
    }
}

/// The flat surface's knots in one direction (openNURBS form): every span of the source
/// cut into equal pieces, and no smoother at a source knot than the source is there.
fn finer(knots: &[f64], order: usize, count: usize) -> Option<(Vec<f64>, Vec<f64>)> {
    let (a, b) = (knots[order - 2], knots[count - 1]);
    let mut breaks: Vec<(f64, usize)> = Vec::new();
    for &k in &knots[order - 2..count] {
        match breaks.last_mut() {
            Some(l) if l.0 == k => l.1 += 1,
            _ => breaks.push((k, 1)),
        }
    }
    let spans = breaks.len() - 1;
    if b <= a || spans == 0 || spans > MOST_PIECES {
        return None;
    }
    let each = PIECES.div_ceil(spans);
    let mut out = vec![a; 3];
    let mut ends = vec![a];
    for s in 0..spans {
        let (lo, hi) = (breaks[s].0, breaks[s + 1].0);
        for k in 1..each {
            let t = lo + (hi - lo) * k as f64 / each as f64;
            out.push(t);
            ends.push(t);
        }
        ends.push(hi);
        if s + 1 < spans {
            // Degree minus multiplicity: how often the source is smooth there.
            let smooth = (order - 1).saturating_sub(breaks[s + 1].1).min(2);
            out.extend(std::iter::repeat_n(hi, 3 - smooth));
        }
    }
    out.extend([b; 3]);
    Some((out, ends))
}

/// A sample along one direction: its parameter, weight, first basis function, and the
/// values and slopes of the basis there.
type Place = (f64, f64, usize, Vec<f64>, Vec<f64>);

/// `s` laid flat with as little distortion as `o` lets it.
pub fn surface(s: &Surface, o: Options) -> Result<FlatSurface, Refused> {
    if !valid(s) {
        return Err(Refused::Invalid);
    }
    let source = Eval::new(s);
    let (ku, us) = finer(&s.knots[0], s.order[0], s.count[0]).ok_or(Refused::TooLarge)?;
    let (kv, vs) = finer(&s.knots[1], s.order[1], s.count[1]).ok_or(Refused::TooLarge)?;
    let (nu, nv) = (ku.len() - 2, kv.len() - 2);
    // A side that is one point (a pole) stays one point: its control points are one
    // unknown.
    let point = |i: usize, j: usize| {
        let c = &s.cvs[(i * s.count[1] + j) * 4..][..4];
        [c[0] / c[3], c[1] / c[3], c[2] / c[3]]
    };
    let size = s
        .cvs
        .chunks(4)
        .flat_map(|c| (0..3).map(|k| (c[k] / c[3] - s.cvs[k] / s.cvs[3]).abs()))
        .fold(0.0, f64::max);
    let one = |pts: Vec<P3>| {
        pts.iter()
            .all(|p| (0..3).all(|k| (p[k] - pts[0][k]).abs() <= 1e-9 * size))
    };
    let (mu, mv) = (s.count[0], s.count[1]);
    let pole_u = [0, mu - 1].map(|i| one((0..mv).map(|j| point(i, j)).collect()));
    let pole_v = [0, mv - 1].map(|j| one((0..mu).map(|i| point(i, j)).collect()));
    let unknown = |i: usize, j: usize| {
        let j = if (i == 0 && pole_u[0]) || (i == nu - 1 && pole_u[1]) {
            0
        } else {
            j
        };
        let i = if (j == 0 && pole_v[0]) || (j == nv - 1 && pole_v[1]) {
            0
        } else {
            i
        };
        i * nv + j
    };
    let flat = |p: &[P2]| Surface {
        order: [4, 4],
        count: [nu, nv],
        knots: [ku.clone(), kv.clone()],
        cvs: (0..nu)
            .flat_map(|i| (0..nv).map(move |j| (i, j)))
            .flat_map(|(i, j)| {
                let q = p[unknown(i, j)];
                [q[0], q[1], 0.0, 1.0]
            })
            .collect(),
        rational: false,
    };
    // The basis of the flat surface at the Gauss points of every piece.
    let blank = flat(&vec![[0.0; 2]; nu * nv]);
    let target = Eval::new(&blank);
    let places = |ends: &[f64], d: usize| -> Vec<Place> {
        ends.windows(2)
            .flat_map(|w| {
                let (m, h) = (0.5 * (w[0] + w[1]), 0.5 * (w[1] - w[0]));
                GAUSS.map(|(x, g)| (m + h * x, g * h))
            })
            .map(|(t, g)| {
                let (at, n, dn) = target.basis(d, t);
                (t, g, at, n, dn)
            })
            .collect()
    };
    let (gu, gv) = (places(&us, 0), places(&vs, 1));
    let mut pieces = Pieces::default();
    for (u, wu, iu, bu, du) in &gu {
        for (v, wv, iv, bv, dv) in &gv {
            let [_, a, b] = source.jet(*u, *v);
            // The frame: x along the U direction, y across it on the surface. (u, v)
            // moves by [la, across; 0, high] in it.
            let la = dot3(a, a).sqrt();
            let across = dot3(a, b) / la;
            let high = (dot3(b, b) - across * across).max(0.0).sqrt();
            let area = la * high;
            if area.is_nan()
                || area
                    <= 1e-14 * size * size
                        / ((us[us.len() - 1] - us[0]) * (vs[vs.len() - 1] - vs[0]))
            {
                continue;
            }
            let moved_by = bu.iter().zip(du).enumerate().flat_map(|(i, (n, d))| {
                bv.iter().zip(dv).enumerate().map(move |(j, (m, e))| {
                    let (gu, gv) = (d * m, n * e);
                    (
                        unknown(iu + i, iv + j),
                        [gu / la, (gv - gu * across / la) / high],
                    )
                })
            });
            pieces.push(area * wu * wv, moved_by);
        }
    }
    if pieces.w.is_empty() {
        return Err(Refused::Invalid);
    }
    // Two starts: the middle line of one direction straight, every line across it straight
    // and as long as it is. The better one goes on.
    let greville = |k: &[f64], n: usize| -> Vec<f64> {
        (0..n).map(|i| (k[i] + k[i + 1] + k[i + 2]) / 3.0).collect()
    };
    let (au, av) = (greville(&ku, nu), greville(&kv, nv));
    let run = |from: f64, ts: &[f64], speed: &dyn Fn(f64) -> f64| -> Vec<f64> {
        let mut out = Vec::with_capacity(ts.len());
        for (k, &t) in ts.iter().enumerate() {
            let (base, a) = if k == 0 {
                (0.0, from)
            } else {
                (out[k - 1], ts[k - 1])
            };
            let cuts = if k == 0 { ts.len() } else { 2 };
            let h = (t - a) / cuts as f64;
            let mut sum = 0.0;
            for c in 0..cuts {
                for (x, g) in GAUSS {
                    sum += g * speed(a + h * (c as f64 + 0.5 + 0.5 * x));
                }
            }
            out.push(base + sum * 0.5 * h);
        }
        out
    };
    let long = |p: P3| dot3(p, p).sqrt();
    let (mid_u, mid_v) = (
        0.5 * (us[0] + us[us.len() - 1]),
        0.5 * (vs[0] + vs[vs.len() - 1]),
    );
    let mut along_u = vec![[0.0; 2]; nu * nv];
    let middle = run(mid_v, &av, &|v| long(source.jet(mid_u, v)[2]));
    for (j, v) in av.iter().enumerate() {
        let x = run(mid_u, &au, &|u| long(source.jet(u, *v)[1]));
        for i in 0..nu {
            along_u[i * nv + j] = [x[i], middle[j]];
        }
    }
    let mut along_v = vec![[0.0; 2]; nu * nv];
    let middle = run(mid_u, &au, &|u| long(source.jet(u, mid_v)[1]));
    for (i, u) in au.iter().enumerate() {
        let y = run(mid_v, &av, &|v| long(source.jet(*u, v)[2]));
        for j in 0..nv {
            along_v[i * nv + j] = [middle[i], y[j]];
        }
    }
    let even = Cost {
        stretch: 1.0,
        compression: 1.0,
        area: 0.0,
    };
    let mut p = if pieces.energy(&along_u, even) <= pieces.energy(&along_v, even) {
        along_u
    } else {
        along_v
    };
    pieces.settle(&mut p, o);
    let (stretch, compression, folded) = pieces.extremes(&p);
    if folded || !p.iter().flatten().all(|v| v.is_finite()) {
        return Err(Refused::Folded);
    }
    let mut made = flat(&p);
    let low = [0, 1].map(|c| {
        made.cvs
            .chunks(4)
            .map(|q| q[c])
            .fold(f64::INFINITY, f64::min)
    });
    for q in made.cvs.chunks_mut(4) {
        (q[0], q[1]) = (q[0] - low[0], q[1] - low[1]);
    }
    let (before, after) = (edges(&source), edges(&Eval::new(&made)));
    let worst = (0..4)
        .max_by(|a, b| {
            let off = |k: usize| (after[k] - before[k]).abs();
            off(*a).total_cmp(&off(*b))
        })
        .unwrap_or(0);
    let area_after = (0..pieces.w.len())
        .map(|k| {
            let [s, t] = Pieces::ratios(pieces.map(k, &p));
            pieces.w[k] * s * t
        })
        .sum();
    Ok(FlatSurface {
        surface: made,
        off: Distortion {
            area_before: pieces.w.iter().sum(),
            area_after,
            edge_change: (after[worst] - before[worst]).abs(),
            edge_length: before[worst],
            stretch,
            compression,
        },
    })
}

fn dot3(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A mesh laid flat, every face kept. `faces` repeat their last index for a triangle.
/// Vertices at the same place count as one. The longest border becomes the outline.
pub fn mesh(points: &[P3], faces: &[[u32; 4]], o: Options) -> Result<FlatMesh, Refused> {
    use std::collections::HashMap;
    if points.len() > MOST_VERTICES {
        return Err(Refused::TooLarge);
    }
    if faces.is_empty()
        || points.iter().flatten().any(|v| !v.is_finite())
        || faces.iter().flatten().any(|i| *i as usize >= points.len())
    {
        return Err(Refused::Invalid);
    }
    // One unknown per place that a face uses.
    let mut places: HashMap<[u64; 3], usize> = HashMap::new();
    let mut at: Vec<P3> = Vec::new();
    let mut of = vec![usize::MAX; points.len()];
    for &i in faces.iter().flatten() {
        let p = points[i as usize];
        let key = p.map(|v| (v + 0.0).to_bits());
        of[i as usize] = *places.entry(key).or_insert_with(|| {
            at.push(p);
            at.len() - 1
        });
    }
    let n = at.len();
    let loops: Vec<Vec<usize>> = faces
        .iter()
        .map(|f| {
            let mut l: Vec<usize> = f.iter().map(|i| of[*i as usize]).collect();
            l.dedup();
            while l.len() > 1 && l[0] == l[l.len() - 1] {
                l.pop();
            }
            l
        })
        .filter(|l| l.len() > 2)
        .collect();
    // Every edge once each way at most; the ones used one way only are the border.
    let mut once: HashMap<(usize, usize), ()> = HashMap::new();
    let mut edges_all = 0_usize;
    for l in &loops {
        for (k, a) in l.iter().enumerate() {
            let b = l[(k + 1) % l.len()];
            if once.insert((*a, b), ()).is_some() {
                return Err(Refused::NotManifold);
            }
            if !once.contains_key(&(b, *a)) {
                edges_all += 1;
            }
        }
    }
    let mut next: HashMap<usize, usize> = HashMap::new();
    for &(a, b) in once.keys() {
        if !once.contains_key(&(b, a)) && next.insert(a, b).is_some() {
            return Err(Refused::NotManifold);
        }
    }
    if next.is_empty() {
        return Err(Refused::Closed);
    }
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for l in &loops {
        for w in l.windows(2) {
            let (a, b) = (root(&mut parent, w[0]), root(&mut parent, w[1]));
            parent[a] = b;
        }
    }
    let first = root(&mut parent, 0);
    if (0..n).any(|i| root(&mut parent, i) != first) {
        return Err(Refused::Apart);
    }
    let length = |a: usize, b: usize| {
        let d = [0, 1, 2].map(|k| at[a][k] - at[b][k]);
        dot3(d, d).sqrt()
    };
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut seen = vec![false; n];
    let mut borders: Vec<(f64, Vec<usize>)> = Vec::new();
    for s in starts {
        let (mut l, mut long, mut i) = (Vec::new(), 0.0, s);
        while !seen[i] {
            seen[i] = true;
            l.push(i);
            let Some(&j) = next.get(&i) else {
                return Err(Refused::NotManifold);
            };
            long += length(i, j);
            i = j;
        }
        if !l.is_empty() {
            borders.push((long, l));
        }
    }
    // Euler: a disc with borders - 1 holes.
    if n + loops.len() + borders.len() != edges_all + 2 {
        return Err(Refused::Handle);
    }
    let size2 = at
        .iter()
        .map(|p| {
            let d = [0, 1, 2].map(|k| p[k] - at[0][k]);
            dot3(d, d)
        })
        .fold(0.0, f64::max);
    let mut pieces = Pieces::default();
    let mut triangle = |t: [usize; 3], share: f64| {
        let e = [1, 2].map(|k| [0, 1, 2].map(|c| at[t[k]][c] - at[t[0]][c]));
        let la = dot3(e[0], e[0]).sqrt();
        if la <= 0.0 {
            return;
        }
        let x = dot3(e[0], e[1]) / la;
        let y = (dot3(e[1], e[1]) - x * x).max(0.0).sqrt();
        if la * y <= 1e-14 * size2 {
            return;
        }
        let (g1, g2) = ([1.0 / la, -x / (la * y)], [0.0, 1.0 / y]);
        let g0 = [-g1[0] - g2[0], -g1[1] - g2[1]];
        pieces.push(0.5 * la * y * share, [(t[0], g0), (t[1], g1), (t[2], g2)]);
    };
    for l in &loops {
        match l[..] {
            [a, b, c] => triangle([a, b, c], 1.0),
            // Both ways to cut a quad, half each.
            [a, b, c, d] => {
                for t in [[a, b, c], [a, c, d], [a, b, d], [b, c, d]] {
                    triangle(t, 0.5);
                }
            }
            _ => unreachable!("three or four corners"),
        }
    }
    if pieces.w.is_empty() {
        return Err(Refused::Invalid);
    }
    let mut p = spread(n, &loops, &borders, pieces.w.iter().sum());
    pieces.settle(&mut p, o);
    let (stretch, compression, folded) = pieces.extremes(&p);
    if folded || !p.iter().flatten().all(|v| v.is_finite()) {
        return Err(Refused::Folded);
    }
    let low = [0, 1].map(|c| p.iter().map(|q| q[c]).fold(f64::INFINITY, f64::min));
    for q in &mut p {
        *q = [q[0] - low[0], q[1] - low[1]];
    }
    let flat = |a: usize, b: usize| {
        let d = [p[a][0] - p[b][0], p[a][1] - p[b][1]];
        (d[0] * d[0] + d[1] * d[1]).sqrt()
    };
    let (edge_change, edge_length) = borders
        .iter()
        .map(|(long, l)| {
            let after: f64 = (0..l.len()).map(|k| flat(l[k], l[(k + 1) % l.len()])).sum();
            ((after - long).abs(), *long)
        })
        .fold((0.0, borders[0].0), |m, b| if b.0 > m.0 { b } else { m });
    let area_after = (0..pieces.w.len())
        .map(|k| {
            let [s, t] = Pieces::ratios(pieces.map(k, &p));
            pieces.w[k] * s * t
        })
        .sum();
    Ok(FlatMesh {
        points: of
            .iter()
            .map(|i| if *i == usize::MAX { [0.0; 2] } else { p[*i] })
            .collect(),
        off: Distortion {
            area_before: pieces.w.iter().sum(),
            area_after,
            edge_change,
            edge_length,
            stretch,
            compression,
        },
    })
}

/// A start without folds for a mesh: the longest border on a circle of the mesh's area,
/// every other vertex in the middle of its neighbours (Tutte).
fn spread(n: usize, loops: &[Vec<usize>], borders: &[(f64, Vec<usize>)], area: f64) -> Vec<P2> {
    use narwhal_detmath::DetMath;
    let (_, outline) = borders
        .iter()
        .reduce(|a, b| if b.0 > a.0 { b } else { a })
        .expect("a border");
    let radius = (area / std::f64::consts::PI).sqrt();
    let mut p = vec![[0.0; 2]; n];
    let mut held = vec![false; n];
    for (k, i) in outline.iter().enumerate() {
        let t = 2.0 * std::f64::consts::PI * k as f64 / outline.len() as f64;
        p[*i] = [radius * t.dcos(), radius * t.dsin()];
        held[*i] = true;
    }
    let mut near: Vec<Vec<usize>> = vec![Vec::new(); n];
    for l in loops {
        for (k, a) in l.iter().enumerate() {
            for b in l.iter().skip(k + 1) {
                near[*a].push(*b);
                near[*b].push(*a);
            }
        }
    }
    // A hole's border would collapse inwards: a fan to its middle keeps it open, which
    // the sum over its own members is.
    for (_, l) in borders.iter().filter(|b| b.1 != *outline) {
        for (k, a) in l.iter().enumerate() {
            let b = l[(k + l.len() / 2) % l.len()];
            near[*a].push(b);
            near[b].push(*a);
        }
    }
    // Conjugate gradients on the graph Laplacian of the free vertices.
    let free: Vec<usize> = (0..n).filter(|i| !held[*i]).collect();
    #[allow(clippy::needless_range_loop)]
    for c in 0..2 {
        let apply = |x: &[f64]| -> Vec<f64> {
            free.iter()
                .map(|&i| {
                    near[i].len() as f64 * x[i]
                        - near[i]
                            .iter()
                            .filter(|j| !held[**j])
                            .map(|j| x[*j])
                            .sum::<f64>()
                })
                .collect()
        };
        let mut x = vec![0.0; n];
        let mut r: Vec<f64> = free
            .iter()
            .map(|&i| near[i].iter().filter(|j| held[**j]).map(|j| p[*j][c]).sum())
            .collect();
        let mut dir = vec![0.0; n];
        for (k, &i) in free.iter().enumerate() {
            dir[i] = r[k];
        }
        let mut rr: f64 = r.iter().map(|v| v * v).sum();
        let goal = rr * 1e-20;
        for _ in 0..(4 * n).min(20_000) {
            if rr <= goal || rr <= 0.0 {
                break;
            }
            let h = apply(&dir);
            let bend: f64 = free.iter().zip(&h).map(|(i, h)| dir[*i] * h).sum();
            if bend.is_nan() || bend <= 0.0 {
                break;
            }
            let a = rr / bend;
            for (k, &i) in free.iter().enumerate() {
                x[i] += a * dir[i];
                r[k] -= a * h[k];
            }
            let now: f64 = r.iter().map(|v| v * v).sum();
            for (k, &i) in free.iter().enumerate() {
                dir[i] = r[k] + now / rr * dir[i];
            }
            rr = now;
        }
        for &i in &free {
            p[i][c] = x[i];
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_1_SQRT_2, PI};

    const FREE: Options = Options {
        stretchable: true,
        compressible: true,
    };

    /// A sphere of radius `r` as the kernel writes one: U once round, V pole to pole.
    fn sphere(r: f64) -> Surface {
        let w = FRAC_1_SQRT_2;
        let round = [
            (1., 0., 1.),
            (1., 1., w),
            (0., 1., 1.),
            (-1., 1., w),
            (-1., 0., 1.),
            (-1., -1., w),
            (0., -1., 1.),
            (1., -1., w),
            (1., 0., 1.),
        ];
        let arc = [
            (0., -1., 1.),
            (1., -1., w),
            (1., 0., 1.),
            (1., 1., w),
            (0., 1., 1.),
        ];
        let mut cvs = Vec::new();
        for (x, y, a) in round {
            for (s, z, b) in arc {
                let w = a * b;
                cvs.extend([x * s * r * w, y * s * r * w, z * r * w, w]);
            }
        }
        Surface {
            order: [3, 3],
            count: [9, 5],
            knots: [
                vec![0., 0., 1., 1., 2., 2., 3., 3., 4., 4.],
                vec![0., 0., 1., 1., 2., 2.],
            ],
            cvs,
            rational: true,
        }
    }

    /// z = x^2 / 4 over 0..4, `h` wide: bent one way only.
    fn bent(h: f64) -> Surface {
        let mut cvs = Vec::new();
        for (x, z) in [(0., 0.), (2., 0.), (4., 4.)] {
            for y in [0., h] {
                cvs.extend([x, y, z, 1.0]);
            }
        }
        Surface {
            order: [3, 2],
            count: [3, 2],
            knots: [vec![0., 0., 1., 1.], vec![0., h]],
            cvs,
            rational: false,
        }
    }

    fn apart(a: P2, b: P2) -> f64 {
        let d = [a[0] - b[0], a[1] - b[1]];
        (d[0] * d[0] + d[1] * d[1]).sqrt()
    }

    fn span(points: impl Iterator<Item = f64> + Clone) -> f64 {
        points.clone().fold(f64::NEG_INFINITY, f64::max) - points.fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn a_surface_bent_one_way_keeps_its_lengths() {
        // The length of z = x^2 / 4 from 0 to 4: sqrt(20) + asinh(2).
        let long = 20.0_f64.sqrt() + 1.443_635_475_178_810_3;
        let f = surface(&bent(3.0), FREE).unwrap();
        assert!((f.off.area_before - 3.0 * long).abs() < 1e-6, "{f:?}");
        assert!(
            f.off.area_error() < 1e-6 && f.off.edge_change < 1e-4,
            "{:?}",
            f.off
        );
        assert!(
            f.off.stretch < 1e-3 && f.off.compression < 1e-3,
            "{:?}",
            f.off
        );
        assert!(f.surface.cvs.chunks(4).all(|c| c[2] == 0.0 && c[3] == 1.0));
        // Its four corners are those of a rectangle.
        let c = |k: usize| [f.surface.cvs[k * 4], f.surface.cvs[k * 4 + 1]];
        let (n, m) = (f.surface.count[0], f.surface.count[1]);
        let diagonal = (long * long + 9.0).sqrt();
        assert!((apart(c(0), c(n * m - 1)) - diagonal).abs() < 1e-4);
        assert!((apart(c(m - 1), c((n - 1) * m)) - diagonal).abs() < 1e-4);
    }

    #[test]
    fn a_sphere_is_flat_with_less_distortion_than_smash() {
        let f = surface(&sphere(2.0), FREE).unwrap();
        assert!((f.off.area_before - 16.0 * PI).abs() < 1e-4);
        assert!(
            f.off.stretch > 0.05 && f.off.compression > 0.05,
            "{:?}",
            f.off
        );
        let s = crate::smash::smash(&sphere(2.0)).unwrap();
        assert!(
            f.off.area_error() < 0.01 && s.area_error() > 0.05,
            "{:?}",
            f.off
        );
        // Both poles stay one point.
        let (n, m) = (f.surface.count[0], f.surface.count[1]);
        for j in [0, m - 1] {
            for i in 1..n {
                let k = (i * m + j) * 4;
                assert_eq!(f.surface.cvs[k..k + 4], f.surface.cvs[j * 4..j * 4 + 4]);
            }
        }
    }

    #[test]
    fn what_is_not_wanted_is_kept_small() {
        let free = surface(&sphere(1.0), FREE).unwrap().off;
        let only = |stretchable| {
            surface(
                &sphere(1.0),
                Options {
                    stretchable,
                    compressible: !stretchable,
                },
            )
            .unwrap()
            .off
        };
        let (grows, shrinks) = (only(true), only(false));
        assert!(grows.compression < 0.5 * free.compression && grows.area_after > grows.area_before);
        assert!(shrinks.stretch < 0.5 * free.stretch && shrinks.area_after < shrinks.area_before);
    }

    fn flat_strip(along: [P3; 3], across: P3) -> Surface {
        let mut cvs = Vec::new();
        for p in along {
            cvs.extend([p[0], p[1], p[2], 1.0]);
            cvs.extend([p[0] + across[0], p[1] + across[1], p[2] + across[2], 1.0]);
        }
        Surface {
            order: [2, 2],
            count: [3, 2],
            knots: [vec![0., 1., 2.], vec![0., 1.]],
            cvs,
            rational: false,
        }
    }

    #[test]
    fn a_crease_and_slanted_sides_are_kept() {
        // Legs of 1 and 3 over equal parameters, folded at a right angle.
        let s = flat_strip([[0.; 3], [1., 0., 0.], [1., 0., 3.]], [0., 2., 0.]);
        let f = surface(&s, FREE).unwrap();
        assert!(
            f.off.stretch < 1e-6 && f.off.compression < 1e-6,
            "{:?}",
            f.off
        );
        assert!((f.off.area_after - 8.0).abs() < 1e-6);
        // A parallelogram: its sides are not square to each other.
        let s = flat_strip([[0.; 3], [2., 0., 1.], [4., 0., 2.]], [1., 2., 0.]);
        let f = surface(&s, FREE).unwrap();
        assert!(
            f.off.stretch < 1e-6 && f.off.compression < 1e-6,
            "{:?}",
            f.off
        );
        let c = |k: usize| [f.surface.cvs[k * 4], f.surface.cvs[k * 4 + 1]];
        let (n, m) = (f.surface.count[0], f.surface.count[1]);
        assert!((apart(c(0), c(n * m - 1)) - 33.0_f64.sqrt()).abs() < 1e-5);
        assert!((apart(c(m - 1), c((n - 1) * m)) - 17.0_f64.sqrt()).abs() < 1e-5);
        // It starts at the origin.
        for k in 0..2 {
            let low = f.surface.cvs.chunks(4).map(|q| q[k]).fold(9.0, f64::min);
            assert_eq!(low, 0.0);
        }
    }

    #[test]
    fn a_bad_surface_is_refused() {
        let mut s = bent(1.0);
        s.cvs.pop();
        assert_eq!(surface(&s, FREE), Err(Refused::Invalid));
    }

    /// A strip of quads bent round a quarter of a cylinder, `n` by `m`.
    fn strip(n: usize, m: usize) -> (Vec<P3>, Vec<[u32; 4]>) {
        use narwhal_detmath::DetMath;
        let mut p = Vec::new();
        for i in 0..=n {
            let t = 0.5 * PI * i as f64 / n as f64;
            for j in 0..=m {
                p.push([2.0 * t.dcos(), 2.0 * t.dsin(), j as f64]);
            }
        }
        let mut f = Vec::new();
        for i in 0..n {
            for j in 0..m {
                let a = (i * (m + 1) + j) as u32;
                let b = a + m as u32 + 1;
                f.push([a, b, b + 1, a + 1]);
            }
        }
        (p, f)
    }

    #[test]
    fn a_bent_mesh_is_flat_with_its_lengths() {
        let (p, f) = strip(12, 3);
        let r = mesh(&p, &f, FREE).unwrap();
        assert!(
            r.off.stretch < 1e-6 && r.off.compression < 1e-6,
            "{:?}",
            r.off
        );
        // Twelve chords of 2 x 2 x sin(3.75 degrees) by 3.
        let chord: f64 = 4.0 * 0.065_403_129_230_143_06;
        let (a, b) = (r.points[0], r.points[p.len() - 1]);
        let d = apart(a, b);
        assert!(
            (d - (144.0 * chord * chord + 9.0).sqrt()).abs() < 1e-6,
            "{d}"
        );
        assert!(span(r.points.iter().map(|q| q[0])) > 2.9);
        // Every face with vertices of its own: vertices at one place are one.
        let own: Vec<P3> = f.iter().flatten().map(|i| p[*i as usize]).collect();
        let faces: Vec<[u32; 4]> = (0..f.len() as u32)
            .map(|k| [4 * k, 4 * k + 1, 4 * k + 2, 4 * k + 3])
            .collect();
        let q = mesh(&own, &faces, FREE).unwrap();
        assert!(q.off.stretch < 1e-6 && q.off.edge_length == r.off.edge_length);
    }

    #[test]
    fn a_plate_with_a_hole_stays_what_it_is() {
        // 5 x 5 squares without the middle one.
        let p: Vec<P3> = (0..36)
            .map(|k| [(k % 6) as f64, (k / 6) as f64, 7.0])
            .collect();
        let f: Vec<[u32; 4]> = (0..25)
            .filter(|k| *k != 12)
            .map(|k| {
                let a = (k / 5 * 6 + k % 5) as u32;
                [a, a + 1, a + 7, a + 6]
            })
            .collect();
        let r = mesh(&p, &f, FREE).unwrap();
        assert!(
            r.off.stretch < 1e-6 && r.off.compression < 1e-6,
            "{:?}",
            r.off
        );
        assert!((r.off.area_after - 24.0).abs() < 1e-6);
    }

    #[test]
    fn meshes_that_cannot_open_flat_are_refused_by_reason() {
        let box_ = |keep: usize| {
            let p: Vec<P3> = (0..8)
                .map(|k| [(k & 1) as f64, (k >> 1 & 1) as f64, (k >> 2) as f64])
                .collect();
            let f = [
                [0, 2, 3, 1],
                [4, 5, 7, 6],
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [0, 4, 6, 2],
                [1, 3, 7, 5],
            ];
            mesh(&p, &f[..keep], FREE)
        };
        assert_eq!(box_(6).unwrap_err(), Refused::Closed);
        assert_eq!(box_(2).unwrap_err(), Refused::Apart);
        assert!(box_(5).is_ok());
        let (p, mut f) = strip(2, 2);
        f[0].reverse();
        assert_eq!(mesh(&p, &f, FREE).unwrap_err(), Refused::NotManifold);
        assert_eq!(
            mesh(&p, &[[0, 1, 99, 99]], FREE).unwrap_err(),
            Refused::Invalid
        );
        // A 4 x 4 torus without one square: one border, and a handle.
        let p: Vec<P3> = (0..16)
            .map(|k| [(k % 4) as f64, (k / 4) as f64, (k * k % 7) as f64])
            .collect();
        let f: Vec<[u32; 4]> = (1..16)
            .map(|k: u32| {
                let (i, j) = (k % 4, k / 4);
                let at = |i: u32, j: u32| j % 4 * 4 + i % 4;
                [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]
            })
            .collect();
        assert_eq!(mesh(&p, &f, FREE).unwrap_err(), Refused::Handle);
    }
}
