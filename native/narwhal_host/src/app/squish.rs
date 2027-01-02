// SPDX-License-Identifier: GPL-3.0-or-later
//! Squish (#1881): surfaces, polysurfaces and open meshes laid flat on the world XY plane,
//! their area kept as close as possible. The source stays; one Undo step.
//!
//! * What unrolls exactly (planes, cylinders, cones, and polysurfaces of them, kept
//!   joined) goes through UnrollSrf's exact code.
//! * One untrimmed surface that does not (a sphere, a freeform surface) is flattened
//!   APPROXIMATELY by `pure_core::squish`, a mesh likewise on its own vertices. The command
//!   line says so each time, with the measured change of area, border and length.
//! * Curves and points picked on the surface in a second step go along: exactly on the
//!   exact way; else a point keeps its place in the surface's own parameters and a curve is
//!   fitted to its image within the model tolerance.
//!
//! OURS: Stretchable=No or Compressible=No makes that change of length count a hundred
//! times as much, which keeps it small but does not forbid it; with both No a surface that
//! needs either is refused. The wording, and where the flat shape lies.
//! Not implemented yet, and said so: KeepLabels=Yes, trimmed surfaces and polysurfaces
//! with a face that does not unroll, curves and points carried on a mesh.
use super::exactcmds::{Kind, Step};
use super::facecmds::FaceEditMade;
use super::*;
use crate::document::{NurbsCurve, NurbsSurface};
use narwhal_host_document as hd;
use narwhal_pure_core::evaluate_uv_pt::point_from_uv;
use narwhal_pure_core::mapped_fit::{fit, Net};
use narwhal_pure_core::nearest::closest_on_nurbs_surface;
use narwhal_pure_core::squish::{self, Distortion, Options, Refused};

const NAME: &str = "Squish";

/// What one picked object is flattened from.
enum Shape {
    Surface {
        /// Its exact shape, for the exact way.
        exact: Option<(hd::ShapeInput, u32)>,
        /// Its one untrimmed surface, or why it has none.
        surface: Result<NurbsSurface, String>,
    },
    Mesh(Vec<P3>, Vec<[u32; 4]>),
}

struct Input {
    id: hd::Id,
    label: String,
    shape: Shape,
}

/// The curves (exact, and as NURBS) and points that go along.
#[derive(Default)]
struct Along {
    exact: Vec<hd::ShapeInput>,
    curves: Vec<NurbsCurve>,
    points: Vec<P3>,
}

fn yn(b: bool) -> &'static str {
    if b {
        "Yes"
    } else {
        "No"
    }
}

fn shown(v: f64) -> String {
    super::measure::fmt_g(v, 4)
}

pub(super) fn prompt(r: &super::exactcmds::Running) -> String {
    if r.set.is_empty() {
        format!(
            "Select surfaces, polysurfaces or meshes to flatten. Press Enter when done \
             ( Stretchable={}  Compressible={}  KeepLabels=No ):",
            yn(r.stretchable),
            yn(r.compressible)
        )
    } else {
        "Select curves and points on the surface to carry along. Press Enter when done:".into()
    }
}

fn why(e: Refused) -> &'static str {
    match e {
        Refused::Invalid => "its data is not valid",
        Refused::TooLarge => "it has too many spans or vertices",
        Refused::Closed => "it is closed; a closed mesh has to be cut open first",
        Refused::Apart => "it is in several pieces; flatten each on its own",
        Refused::NotManifold => {
            "its faces do not run the same way, or more than two meet at an edge"
        }
        Refused::Handle => "it goes round in two ways; it has to be cut open first",
        Refused::Folded => "it cannot be laid flat without folding over",
    }
}

impl App {
    pub(super) fn squish_option(&mut self, opt: &str, val: Option<&str>) -> Changed {
        let r = self.exc.as_mut().expect("running");
        let toggle = |now: bool| match val {
            Some("yes") => true,
            Some("no") => false,
            _ => !now,
        };
        if opt.eq_ignore_ascii_case("Stretchable") {
            r.stretchable = toggle(r.stretchable);
        } else if opt.eq_ignore_ascii_case("Compressible") {
            r.compressible = toggle(r.compressible);
        } else if opt.eq_ignore_ascii_case("KeepLabels") {
            if toggle(false) {
                return self.exc_say(format!("{NAME}: KeepLabels=Yes is not implemented yet"));
            }
        } else {
            return self.exc_say(format!("{NAME}: unknown option {opt}"));
        }
        self.sync();
        Changed::default()
    }

    /// The one untrimmed surface `id` is, or why it is none.
    fn squish_surface(&self, id: hd::Id) -> Result<NurbsSurface, String> {
        let doc = &self.history.authority.as_ref().ok_or("no document")?.doc;
        let shown = doc.display(id).map_err(|e| e.message().to_string())?;
        match crate::authority::from_display(shown) {
            Some(Geometry::Brep { mut faces, edges }) if faces.len() == 1 => {
                if crate::authority::surface_object(&faces, &edges)
                    || super::extend_srf::rectangular_trim(&faces[0])
                {
                    Ok(faces.remove(0).surface)
                } else {
                    Err("trimmed surfaces that do not unroll are not implemented yet".into())
                }
            }
            Some(Geometry::Brep { .. }) => {
                Err("polysurfaces with a face that does not unroll are not implemented yet".into())
            }
            _ => Err("not a surface, polysurface or mesh".into()),
        }
    }

    /// Reads the picked objects, then flattens them on the worker.
    pub(super) fn squish_run(&mut self) -> Changed {
        let Some(r) = self.exc.as_ref() else {
            return Changed::default();
        };
        let o = Options {
            stretchable: r.stretchable,
            compressible: r.compressible,
        };
        let Some(a) = self.history.authority.as_ref() else {
            return self.exc_end(
                format!("{NAME}: no document: edits need the native document"),
                false,
            );
        };
        let mut notes = Vec::new();
        let mut along = Along::default();
        for &id in &r.carry {
            match self.geometry_of(id) {
                Some(Geometry::Point(p)) => along.points.push(p),
                Some(Geometry::Curve(c)) => match a.doc.exact_shape_input(id) {
                    Ok(s) => {
                        along.exact.push(s);
                        along.curves.push(c);
                    }
                    Err(e) => notes.push(format!("{} ({})", self.label_of(id), e.message())),
                },
                _ => notes.push(format!("{} (not a curve or point)", self.label_of(id))),
            }
        }
        let mut inputs = Vec::new();
        for &id in &r.set {
            let label = self.label_of(id);
            let shape = match self.geometry_of(id) {
                Some(Geometry::Mesh { .. }) => match a.doc.mesh_faces(id) {
                    Ok((v, f)) => Shape::Mesh(v, f),
                    Err(e) => {
                        notes.push(format!("{label} ({})", e.message()));
                        continue;
                    }
                },
                Some(Geometry::Brep { .. } | Geometry::Solid(_)) => Shape::Surface {
                    exact: match a.doc.object(id).and_then(|o| o.master.as_ref()) {
                        Some(_) => a.doc.master_source(id, NAME).ok().map(|(_, f)| f),
                        None => Some(hd::DEFAULT_BINTOOLS_FORMAT),
                    }
                    .and_then(|f| Some((a.doc.exact_shape_input(id).ok()?, f))),
                    surface: self.squish_surface(id),
                },
                _ => {
                    notes.push(format!("{label} (not a surface, polysurface or mesh)"));
                    continue;
                }
            };
            inputs.push(Input { id, label, shape });
        }
        let tol = self.model_tolerance();
        self.face_edit_spawn(Kind::Squish, move || {
            squish_made(inputs, along, o, tol, notes)
        })
    }

    /// The second step's prompt, or the run.
    pub(super) fn squish_enter(&mut self) -> Changed {
        let ids = self.selected_ids();
        let r = self.exc.as_mut().expect("running");
        if !r.set.is_empty() {
            r.carry = ids.into_iter().filter(|i| !r.set.contains(i)).collect();
            return self.squish_run();
        }
        if ids.is_empty() {
            return self.exc_end(format!("{NAME} cancelled"), false);
        }
        r.set = ids;
        r.step = Step::Objects;
        self.scene.selected.clear();
        self.sel_parts.clear();
        self.sync();
        Changed::default()
    }
}

/// How much longer or shorter things became, in words.
fn told(label: &str, off: &Distortion, tol: f64) -> String {
    let most = off.stretch.max(off.compression) * off.area_before.sqrt();
    if most <= tol && off.edge_change <= tol {
        return format!(
            "'{label}' flattened approximately, every length within the model tolerance \
             (edges by up to {}, area by {}%)",
            shown(off.edge_change),
            shown(off.area_error() * 100.0)
        );
    }
    format!(
        "'{label}' flattened APPROXIMATELY: area changed by {}%, edge lengths by up to {} \
         ({}%), stretched by up to {}% and compressed by up to {}%",
        shown(off.area_error() * 100.0),
        shown(off.edge_change),
        shown(off.edge_error() * 100.0),
        shown(off.stretch * 100.0),
        shown(off.compression * 100.0)
    )
}

/// With neither change allowed, only what needs neither is flattened.
fn allowed(off: &Distortion, o: Options, tol: f64) -> bool {
    o.stretchable
        || o.compressible
        || (off.stretch.max(off.compression) * off.area_before.sqrt() <= tol
            && off.edge_change <= tol)
}

const NEEDS_BOTH: &str = "cannot be laid flat without stretching or compressing it; allow \
                          one (Stretchable=Yes or Compressible=Yes)";

fn squish_made(
    inputs: Vec<Input>,
    along: Along,
    o: Options,
    tol: f64,
    left: Vec<String>,
) -> Result<FaceEditMade, String> {
    let err = |e: hd::Error| e.message().to_string();
    let shapes = along
        .exact
        .into_iter()
        .map(|s| s.shape())
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    let refs: Vec<&[u8]> = shapes.iter().map(|s| &s[..]).collect();
    let (mut add, mut more) = (Vec::new(), Vec::new());
    let mut said = Vec::new();
    let mut count = 0;
    let mut curves = 0;
    let mut placed = vec![false; along.points.len()];
    for i in inputs {
        let (id, label) = (i.id, i.label);
        let (exact, surface) = match i.shape {
            Shape::Mesh(points, faces) => {
                match squish::mesh(&points, &faces, o) {
                    Ok(f) if allowed(&f.off, o, tol) => {
                        let flat: Vec<P3> = f.points.iter().map(|p| [p[0], p[1], 0.0]).collect();
                        more.push((id, hd::build::mesh(&flat, &faces).map_err(err)?));
                        count += 1;
                        said.push(told(&label, &f.off, tol));
                    }
                    Ok(_) => said.push(format!("'{label}' {NEEDS_BOTH}")),
                    Err(e) => said.push(format!("'{label}' was not flattened: {}", why(e))),
                }
                continue;
            }
            Shape::Surface { exact, surface } => (exact, surface),
        };
        if let Some((shape, format)) = exact {
            let bytes = shape.shape().map_err(err)?;
            if let Ok(u) =
                hd::Document::faces_unrolled_with(&bytes, &[], format, true, &refs, &along.points)
            {
                for p in u.parts {
                    add.push((id, super::facecmds::prepared(p)?.0));
                }
                for c in u
                    .curves
                    .iter()
                    .flat_map(|c| crate::exact::edge_curves_of(c))
                {
                    for c in c {
                        more.push((id, crate::authority::encode(&Geometry::Curve(c))?));
                        curves += 1;
                    }
                }
                for (k, p) in u.points.iter().enumerate() {
                    if let (Some(p), false) = (p, placed[k]) {
                        placed[k] = true;
                        more.push((id, crate::authority::encode(&Geometry::Point(*p))?));
                    }
                }
                count += 1;
                said.push(format!("'{label}' unrolled exactly"));
                continue;
            }
        }
        let source = match surface {
            Ok(s) => s,
            Err(e) => {
                said.push(format!("'{label}' was not flattened: {e}"));
                continue;
            }
        };
        let flat = match squish::surface(&super::connect_smash::as_core(source.clone()), o) {
            Ok(f) if allowed(&f.off, o, tol) => f,
            Ok(_) => {
                said.push(format!("'{label}' {NEEDS_BOTH}"));
                continue;
            }
            Err(e) => {
                said.push(format!("'{label}' was not flattened: {}", why(e)));
                continue;
            }
        };
        count += 1;
        said.push(told(&label, &flat.off, tol));
        let flat = super::connect_smash::surface_geometry(flat.surface);
        more.push((id, crate::authority::encode(&flat)?));
        let Geometry::Brep { faces, .. } = &flat else {
            unreachable!("a surface")
        };
        let onto = App::surface_record(&faces[0].surface);
        let image = |p: P3| -> Option<P3> {
            let c = closest_on_nurbs_surface(
                source.order,
                source.count,
                source.knots.clone(),
                &source.cvs,
                source.rational,
                p,
                tol,
            )
            .ok()?;
            (c.distance <= tol).then(|| point_from_uv(&onto, c.u, c.v))?
        };
        for (k, p) in along.points.iter().enumerate() {
            if placed[k] {
                continue;
            }
            if let Some(q) = image(*p) {
                placed[k] = true;
                more.push((id, crate::authority::encode(&Geometry::Point(q))?));
            }
        }
        for c in &along.curves {
            let net = Net {
                order: [c.order, 1],
                count: [c.cvs.len() / 4, 1],
                knots: [c.knots.clone(), Vec::new()],
                cvs: c.cvs.clone(),
            };
            // A curve that leaves the surface or crosses the seam it is opened at has no
            // one image: left out.
            if let Ok(f) = fit(&net, |p| image(p).unwrap_or([f64::NAN; 3]), tol) {
                let c = NurbsCurve {
                    order: f.net.order[0],
                    knots: f.net.knots[0].clone(),
                    cvs: f.net.cvs,
                    rational: false,
                };
                more.push((id, crate::authority::encode(&Geometry::Curve(c))?));
                curves += 1;
            }
        }
    }
    let points = placed.iter().filter(|p| **p).count();
    let missed = (along.curves.len().saturating_sub(curves)) + placed.len() - points;
    let mut report = if count == 0 {
        format!("{NAME}: nothing was flattened")
    } else {
        format!("{NAME}: flattened {count} object(s)")
    };
    if count > 0 && curves + points > 0 {
        report += &format!(", carried {curves} curve(s) and {points} point(s)");
    }
    if count > 0 && missed > 0 {
        report += &format!(
            ", {missed} left out (not on one of the surfaces, across its seam, or on a mesh: \
             not implemented yet)"
        );
    }
    if !said.is_empty() {
        report += &format!(": {}", said.join("; "));
    }
    if !left.is_empty() {
        report += &format!(" (skipped {})", left.join(", "));
    }
    if count == 0 {
        (add, more) = (Vec::new(), Vec::new());
    }
    Ok(FaceEditMade::adding(add, more, report))
}

#[cfg(all(test, feature = "exact"))]
#[path = "squish_tests.rs"]
mod tests;
