// SPDX-License-Identifier: GPL-3.0-or-later
//! ClippingSections (#98): the cuts of clipping planes as curves and points, ONE Undo step.
//!
//! The cutting, joining and output options are Section's (`exactcmds::sections_made`), on
//! the clipping planes' own planes. OURS (flagged): Enter without a selected clipping plane
//! takes every one that is on and shown, a selected one cuts also when it is off; a custom
//! depth cuts at its far side too; each plane cuts only the shown objects it applies to
//! (its Objects Clipped lists), without the other clipping planes taking part; the wording.
use super::exactcmds::{
    quiet, section_option, section_opts_text, Kind, Planes, Running, CLIP_GROUP,
};
use super::{App, Changed};
use crate::document::Geometry;
use crate::tess::P3;
use narwhal_host_document as hd;

pub(super) const NAME: &str = "ClippingSections";

/// One clipping plane to cut with.
pub(super) struct Clip {
    /// Its name as messages show it.
    pub(super) label: String,
    /// A point on each cut and its unit normal: the plane, and with a custom depth the
    /// far side.
    pub(super) cuts: Vec<(P3, P3)>,
    /// Per input object: whether the plane clips it.
    pub(super) applies: Vec<bool>,
    /// Per input object: whether views fill this plane's cut of it (Section Style).
    filled: Vec<bool>,
}

pub(super) fn prompt(r: &Running) -> String {
    format!(
        "Select clipping planes. Press Enter when done, or for every enabled one ( {} ):",
        section_opts_text(r.sec, CLIP_GROUP)
    )
}

/// The planes that made nothing, by name, and the fills that were not made. `hit`: what
/// was cut, as (clipping plane, input object); `noted`: the planes that a message already
/// says something about, such as a cut that failed.
pub(super) fn notes(clips: &[Clip], hit: &[(usize, usize)], noted: &[usize]) -> Vec<String> {
    let mut out: Vec<String> = (clips.iter().enumerate())
        .filter(|(k, _)| !noted.contains(k) && !hit.iter().any(|(c, _)| c == k))
        .map(|(_, c)| format!("{} cuts nothing", c.label))
        .collect();
    if hit.iter().any(|&(c, src)| clips[c].filled[src]) {
        out.push("section fills are not made as hatches yet".into());
    }
    out
}

/// The cuts of `c`: its plane, and with a custom depth the far side of what stays visible.
fn cuts(c: &hd::display::ClippingPlane) -> Vec<(P3, P3)> {
    let (o, [x, y, z, _]) = (c.plane[0], c.equation());
    let n = [x, y, z];
    let mut out = vec![(o, n)];
    if c.depth_enabled && c.depth > 0.0 {
        out.push((std::array::from_fn(|i| o[i] - c.depth * n[i]), n));
    }
    out
}

/// Whether the views fill the cut of a solid with `object` by a plane with `plane`.
fn fills(object: &hd::Attributes, plane: &hd::Attributes) -> bool {
    crate::special::section_style_for(object, plane)
        .is_some_and(|s| s.hatch || s.fill != crate::special::FILL_NONE)
}

impl App {
    /// While ClippingSections asks for them, only clipping planes can be picked.
    pub(super) fn clip_sections_admits(&self, k: usize) -> bool {
        if !(self.exc.as_ref()).is_some_and(|r| r.kind == Kind::ClippingSections) {
            return true;
        }
        let doc = self.history.authority.as_ref().map(|a| &a.doc);
        (self.scene.doc.objects.get(k))
            .is_some_and(|o| doc.is_some_and(|d| d.clipping_plane(hd::Id(o.id)).is_some()))
    }

    /// The prompt: an option, or Enter, which cuts.
    pub(super) fn clip_sections_input(&mut self, text: &str) -> Changed {
        let Some(r) = self.exc.as_mut() else {
            return Changed::default();
        };
        if text.is_empty() {
            return self.clip_sections_run();
        }
        let (opt, val) = match text.split_once('=') {
            Some((o, v)) => (o.trim(), Some(v.trim().to_lowercase())),
            None => (text, None),
        };
        match section_option(&mut r.sec, opt, val.as_deref(), CLIP_GROUP) {
            Some(Ok(())) => {
                self.sync();
                quiet()
            }
            Some(Err(e)) => self.exc_say(format!("{NAME}: {e}")),
            None => self.exc_say(format!("{NAME}: {text} is not an option")),
        }
    }

    fn clip_sections_run(&mut self) -> Changed {
        let (Some(r), Some(a)) = (self.exc.as_ref(), self.history.authority.as_ref()) else {
            return Changed::default();
        };
        let (opts, doc) = (r.sec, &a.doc);
        let selected = self.selected_ids();
        let mut planes = self.selected_clips();
        let other = selected.len() - planes.len();
        if planes.is_empty() && other > 0 {
            return self.exc_say(format!(
                "{NAME}: no clipping plane is selected -- select one, or nothing for every \
                 enabled one"
            ));
        }
        if planes.is_empty() {
            planes = (self.scene.doc.objects.iter())
                .filter_map(|o| Some((hd::Id(o.id), doc.clipping_plane(hd::Id(o.id))?)))
                .filter(|(_, c)| c.enabled)
                .collect();
        }
        if planes.is_empty() {
            return self.exc_end(format!("{NAME}: there is no enabled clipping plane"), false);
        }
        // What can be cut: the shown curves, surfaces and solids. Meshes, SubDs and blocks
        // are counted; lights and clipping planes are shown as annotations, and a section fill
        // is no object of the document.
        let (mut ids, mut meshes, mut subds, mut blocks) = (Vec::new(), 0, 0, 0);
        for o in &self.scene.doc.objects {
            let id = hd::Id(o.id);
            if doc.object(id).is_none() {
                continue;
            }
            let clipped = planes.iter().any(|(_, c)| doc.clip_applies(c, id));
            match o.geometry {
                Geometry::Mesh { .. } => meshes += usize::from(clipped),
                Geometry::SubD(_) => subds += usize::from(clipped),
                Geometry::Instance(_) => blocks += usize::from(clipped),
                Geometry::Curve(_) | Geometry::Brep { .. } | Geometry::Solid(_) => ids.push(id),
                Geometry::Point(_) | Geometry::Points(_) | Geometry::Annotation { .. } => {}
            }
        }
        let clips = (planes.iter())
            .map(|(id, c)| {
                let plane = doc.object(*id).map(|o| &o.attributes);
                let solid = |i: &hd::Id| {
                    (self.geometry_of(*i)).is_some_and(|g| matches!(g, Geometry::Solid(_)))
                };
                Clip {
                    label: self.label_of(*id),
                    cuts: cuts(c),
                    applies: ids.iter().map(|i| doc.clip_applies(c, *i)).collect(),
                    filled: (ids.iter())
                        .map(|i| {
                            let object = doc.object(*i).map(|o| &o.attributes);
                            !opts.curves_only
                                && solid(i)
                                && object.zip(plane).is_some_and(|(o, p)| fills(o, p))
                        })
                        .collect(),
                }
            })
            .collect();
        for (n, what) in [
            (meshes, "mesh(es)"),
            (subds, "SubD(s)"),
            (blocks, "block instance(s)"),
        ] {
            if n > 0 {
                self.hud.cmd.message(format!(
                    "{NAME}: cutting {n} {what} is not implemented yet -- left out"
                ));
            }
        }
        if other > 0 {
            self.hud.cmd.message(format!(
                "{NAME}: {other} selected object(s) left out (not a clipping plane)"
            ));
        }
        self.sections_run(&ids, Planes::Clips(clips), opts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{app, typed};
    use hd::display::{ClippingPlane, Participation};

    fn last(a: &App) -> String {
        a.hud.cmd.transcript().last().cloned().unwrap_or_default()
    }
    fn said(a: &App, s: &str) -> bool {
        a.hud.cmd.transcript().iter().any(|l| l.contains(s))
    }
    #[cfg(feature = "exact")]
    fn doc(a: &App) -> &hd::Document {
        &a.history.authority.as_ref().unwrap().doc
    }
    /// The last object made, after the scene is refreshed.
    fn fresh(a: &mut App) -> hd::Id {
        a.history.refresh(&mut a.scene.doc).unwrap();
        a.scene.rebuild();
        a.sync();
        hd::Id(a.scene.doc.objects.last().unwrap().id)
    }
    /// A vertical line through (x, y), from z = 0 to z = 10.
    fn pole(a: &mut App, x: f64, y: f64) -> hd::Id {
        let n = a.scene.doc.objects.len();
        typed(a, &format!("Line\n{x},{y},0\n{x},{y},10\n"));
        assert_eq!(a.scene.doc.objects.len(), n + 1, "{}", last(a));
        a.scene.selected.clear();
        fresh(a)
    }
    /// A level clipping plane at height `z`, keeping what is below it.
    fn level(z: f64) -> ClippingPlane {
        ClippingPlane {
            plane: [
                [0.0, 0.0, z],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            extents: [-1.0, 1.0, -1.0, 1.0],
            enabled: true,
            viewports: Vec::new(),
            depth_enabled: false,
            depth: 0.0,
            participation: Participation::default(),
        }
    }
    fn clip(a: &mut App, name: &str, c: &ClippingPlane) -> hd::Id {
        a.ensure_authority().unwrap();
        let h = a.history.authority.as_mut().unwrap();
        let layer = h.layer().unwrap();
        let id = h
            .step("Clip", |t| {
                let id = t.add_clipping_plane(c, layer)?;
                t.set_object_name(id, name)?;
                Ok(id)
            })
            .unwrap();
        fresh(a);
        a.scene.selected.clear();
        id
    }
    #[cfg(feature = "exact")]
    fn select(a: &mut App, ids: &[hd::Id]) {
        a.scene.selected = ids
            .iter()
            .map(|i| {
                a.scene
                    .doc
                    .objects
                    .iter()
                    .position(|o| o.id == i.0)
                    .unwrap() as u32
            })
            .collect();
    }
    fn points(a: &App) -> Vec<P3> {
        let mut p: Vec<P3> = (a.scene.doc.objects.iter())
            .filter_map(|o| match &o.geometry {
                Geometry::Point(p) => Some(*p),
                _ => None,
            })
            .collect();
        p.sort_by(|a, b| a.partial_cmp(b).unwrap());
        p
    }
    #[cfg(feature = "exact")]
    fn near(got: &[P3], want: &[P3]) -> bool {
        got.len() == want.len()
            && (got.iter().zip(want)).all(|(p, q)| (0..3).all(|i| (p[i] - q[i]).abs() < 1e-9))
    }

    /// Enter alone cuts with every enabled plane, a depth also at its far side, in ONE
    /// Undo step; the planes and the cut curves stay as they were.
    #[cfg(feature = "exact")]
    #[test]
    fn enter_cuts_with_every_enabled_plane_and_its_far_side() {
        let mut a = app();
        pole(&mut a, 1.0, 2.0);
        clip(&mut a, "Low", &level(3.0));
        let deep = ClippingPlane {
            depth_enabled: true,
            depth: 2.0,
            ..level(8.0)
        };
        clip(&mut a, "Deep", &deep);
        // A depth that is switched off does not cut.
        clip(
            &mut a,
            "Plain",
            &ClippingPlane {
                depth: 1.5,
                ..level(9.0)
            },
        );
        clip(
            &mut a,
            "Off",
            &ClippingPlane {
                enabled: false,
                ..level(5.0)
            },
        );
        let (n, undos) = (a.scene.doc.objects.len(), doc(&a).undo_count());
        let planes = doc(&a).clipping_planes();
        typed(&mut a, "ClippingSections\n\n");
        let want = [3.0, 6.0, 8.0, 9.0].map(|z| [1.0, 2.0, z]);
        assert!(near(&points(&a), &want), "{:?} {}", points(&a), last(&a));
        assert_eq!(a.scene.doc.objects.len(), n + 4);
        assert_eq!(doc(&a).undo_count(), undos + 1);
        assert_eq!(doc(&a).clipping_planes(), planes);
        typed(&mut a, "Undo\n");
        assert_eq!(a.scene.doc.objects.len(), n);
        typed(&mut a, "Redo\n");
        assert!(near(&points(&a), &want));
    }

    /// Selected planes cut alone, one that is off too; other objects selected with them
    /// are named as left out, and alone they are refused.
    #[cfg(feature = "exact")]
    #[test]
    fn selected_planes_cut_alone() {
        let mut a = app();
        let line = pole(&mut a, 1.0, 2.0);
        clip(&mut a, "Low", &level(3.0));
        let off = ClippingPlane {
            enabled: false,
            ..level(5.0)
        };
        let off = clip(&mut a, "Off", &off);
        select(&mut a, &[off, line]);
        typed(&mut a, "ClippingSections\n\n");
        assert!(near(&points(&a), &[[1.0, 2.0, 5.0]]), "{:?}", points(&a));
        assert!(said(&a, "1 selected object(s) left out"));
        let n = a.scene.doc.objects.len();
        select(&mut a, &[line]);
        typed(&mut a, "ClippingSections\n\n");
        assert!(last(&a).contains("no clipping plane is selected"));
        assert!(a.exc.is_some(), "still asking");
        a.key(narwhal_ui_core::routing::Key::Esc, 0, "");
        assert_eq!(a.scene.doc.objects.len(), n);
    }

    /// Each plane cuts only what it clips: listed objects or layers, in or out, and no
    /// hidden object. A hidden plane does not cut.
    #[cfg(feature = "exact")]
    #[test]
    fn each_plane_cuts_the_objects_it_applies_to() {
        let mut a = app();
        let p = pole(&mut a, 1.0, 0.0);
        let q = pole(&mut a, 2.0, 0.0);
        let h = a.history.authority.as_mut().unwrap();
        let other = hd::Layer {
            id: hd::Id::new_random(),
            name: "Other".into(),
            ..h.doc.layers()[0].clone()
        };
        let other = h.step("Layer", |t| t.add_layer(other)).unwrap();
        h.step("move", |t| t.set_object_layer(q, other)).unwrap();
        let at = h.doc.layer_index(other).unwrap();
        let listed = |z: f64, exclusion: bool, objects: Vec<hd::Id>, layers: Vec<i32>| {
            let participation = Participation {
                enabled: true,
                exclusion,
                objects,
                layers,
            };
            ClippingPlane {
                participation,
                ..level(z)
            }
        };
        clip(&mut a, "A", &listed(1.0, false, vec![p], vec![]));
        clip(&mut a, "B", &listed(2.0, true, vec![p], vec![]));
        clip(&mut a, "C", &listed(3.0, false, vec![], vec![at]));
        clip(&mut a, "D", &listed(4.0, true, vec![], vec![at]));
        let gone = pole(&mut a, 3.0, 0.0);
        let plane = clip(&mut a, "E", &level(5.0));
        select(&mut a, &[gone, plane]);
        typed(&mut a, "Hide\n");
        typed(&mut a, "ClippingSections\n\n");
        let want = [
            [1.0, 0.0, 1.0],
            [1.0, 0.0, 4.0],
            [2.0, 0.0, 2.0],
            [2.0, 0.0, 3.0],
        ];
        assert!(near(&points(&a), &want), "{:?} {}", points(&a), last(&a));
    }

    /// One group per clipping plane (both of its cuts), and each result on its source's
    /// layer, when asked for.
    #[cfg(feature = "exact")]
    #[test]
    fn groups_and_properties_follow_the_options() {
        let mut a = app();
        let p = pole(&mut a, 1.0, 0.0);
        pole(&mut a, 2.0, 0.0);
        let h = a.history.authority.as_mut().unwrap();
        h.step("colour", |t| {
            t.set_object_color(p, hd::SOURCE_OBJECT, [200, 10, 20, 255])
        })
        .unwrap();
        let deep = ClippingPlane {
            depth_enabled: true,
            depth: 2.0,
            ..level(8.0)
        };
        clip(&mut a, "Deep", &deep);
        clip(&mut a, "Low", &level(3.0));
        let before: Vec<hd::Id> = doc(&a).object_ids().to_vec();
        typed(&mut a, "ClippingSections\n");
        assert_eq!(
            a.prompt(),
            "Select clipping planes. Press Enter when done, or for every enabled one \
             ( AssignProperties=ByCurrentLayer  Output=All  GroupObjectsByClippingPlane=No ):"
        );
        typed(&mut a, "GroupObjectsByClippingPlane=Maybe\n");
        assert!(last(&a).contains("GroupObjectsByClippingPlane must be Yes or No"));
        typed(&mut a, "Sideways\n");
        assert!(last(&a).contains("Sideways is not an option"));
        typed(
            &mut a,
            "AssignProperties=ByInputObject\nGroupObjectsByClippingPlane=Yes\n\n",
        );
        let made: Vec<_> = (doc(&a).objects())
            .filter(|o| !before.contains(&o.id))
            .map(|o| (o.attributes.groups.clone(), o.attributes.color_source))
            .collect();
        assert_eq!(made.len(), 6, "{}", last(&a));
        assert_eq!(doc(&a).groups().len(), 2);
        let sizes = |g: &Vec<hd::Id>| made.iter().filter(|(m, _)| m == g).count();
        let mut counts: Vec<usize> = made.iter().map(|(g, _)| sizes(g)).collect();
        counts.sort_unstable();
        assert_eq!(counts, [2, 2, 4, 4, 4, 4]);
        let own = made.iter().filter(|(_, s)| *s == hd::SOURCE_OBJECT);
        assert_eq!(own.count(), 3, "the three cuts of the coloured line");
    }

    /// A plane that cuts nothing is named, and adds nothing; with no cut at all nothing
    /// changes, and without an enabled plane the command ends.
    #[cfg(feature = "exact")]
    #[test]
    fn a_plane_that_cuts_nothing_is_named() {
        let mut a = app();
        pole(&mut a, 1.0, 0.0);
        typed(&mut a, "ClippingSections\n\n");
        assert!(last(&a).contains("there is no enabled clipping plane"));
        assert!(a.exc.is_none());
        let high = clip(&mut a, "High", &level(50.0));
        clip(&mut a, "Low", &level(3.0));
        typed(&mut a, "ClippingSections\n\n");
        assert!(said(&a, "High cuts nothing"), "{}", last(&a));
        assert!(!said(&a, "Low cuts nothing"));
        assert_eq!(points(&a).len(), 1);
        let (n, undos) = (a.scene.doc.objects.len(), doc(&a).undo_count());
        select(&mut a, &[high]);
        typed(&mut a, "ClippingSections\n\n");
        assert!(last(&a).contains("no sections found"), "{}", last(&a));
        assert_eq!(a.scene.doc.objects.len(), n);
        assert_eq!(doc(&a).undo_count(), undos);
    }

    /// A plane with an object that could not be cut (here a line lying in it; in a build
    /// without the exact kernel any line) gets that reason, not "cuts nothing".
    #[test]
    fn a_cut_that_fails_is_not_called_nothing() {
        let mut a = app();
        typed(&mut a, "Line\n1,0,3\n5,0,3\n");
        a.scene.selected.clear();
        fresh(&mut a);
        clip(&mut a, "Low", &level(3.0));
        typed(&mut a, "ClippingSections\n\n");
        assert!(last(&a).contains("(Line1"), "{}", last(&a));
        assert!(!said(&a, "cuts nothing"), "{}", last(&a));
        assert!(points(&a).is_empty());
    }

    /// Meshes and SubDs are not cut yet: counted when a plane clips them.
    #[test]
    fn meshes_and_subds_are_named_as_not_cut_yet() {
        let mut a = app();
        typed(&mut a, "MeshBox\n0,0,0\n4,4,0\n6\n");
        fresh(&mut a);
        let corners = std::array::from_fn(|i| {
            let (x, y) = ([0.0, 4.0, 4.0, 0.0][i % 4], [0.0, 0.0, 4.0, 4.0][i % 4]);
            [x, y, 4.0 * (i / 4) as f64]
        });
        let subd = hd::subd::reference_box(&corners, [2, 2, 2], 0.0).unwrap();
        let h = a.history.authority.as_mut().unwrap();
        let object = (h.doc)
            .new_object(subd.into(), h.doc.current_layer())
            .unwrap();
        h.step("SubD", |t| t.add_object(object)).unwrap();
        fresh(&mut a);
        clip(&mut a, "Low", &level(3.0));
        typed(&mut a, "ClippingSections\n\n");
        assert!(said(&a, "cutting 1 mesh(es) is not implemented yet"));
        assert!(said(&a, "cutting 1 SubD(s) is not implemented yet"));
        assert!(points(&a).is_empty());
    }

    /// While the command asks for planes, nothing else can be picked.
    #[test]
    fn only_clipping_planes_can_be_picked() {
        let mut a = app();
        let line = pole(&mut a, 1.0, 0.0);
        let plane = clip(&mut a, "Low", &level(3.0));
        let at = |a: &App, i: hd::Id| {
            (a.scene.doc.objects.iter())
                .position(|o| o.id == i.0)
                .unwrap()
        };
        let (l, p) = (at(&a, line), at(&a, plane));
        assert!(a.pick_admits(l) && a.pick_admits(p));
        typed(&mut a, "ClippingSections\n");
        assert!(!a.pick_admits(l) && a.pick_admits(p));
        a.key(narwhal_ui_core::routing::Key::Esc, 0, "");
        assert!(a.exc.is_none() && a.pick_admits(l));
    }

    #[test]
    fn clipping_sections_is_on_the_tools_menu() {
        use narwhal_host_chrome::content::MenuRow;
        let mut a = app();
        a.width = 1280;
        a.enable_chrome().unwrap();
        a.resize(1280, 800);
        let menus = a.hud.chrome.as_ref().unwrap().menus();
        let (_, tools) = menus.iter().find(|(name, _)| name == "Tools").unwrap();
        let planes = tools.iter().find_map(|row| match row {
            MenuRow::Submenu { label, rows, .. } if label == "Clipping Planes" => Some(rows),
            _ => None,
        });
        let row = planes.unwrap().iter().find_map(|row| match row {
            MenuRow::Item {
                label,
                command: Some(command),
                enabled,
                ..
            } if command == "clippingsections" => Some((label.clone(), *enabled)),
            _ => None,
        });
        assert_eq!(row, Some(("Clipping Sections".to_string(), true)));
        a.run_chrome_command("clippingsections");
        assert!(a.prompt().starts_with("Select clipping planes"));
    }

    #[cfg(feature = "exact")]
    fn solid(a: &mut App, recipe: &str) -> hd::Id {
        a.ensure_authority().unwrap();
        let g = Geometry::Solid(crate::exact::Source::Recipe(recipe.into()));
        a.history.add(&mut a.scene.doc, g).unwrap();
        fresh(a)
    }

    /// The same curves as Section on the same plane: closed, exact, one per solid.
    #[cfg(feature = "exact")]
    #[test]
    fn a_clipping_plane_cuts_as_section_does() {
        let run = |clipped: bool| {
            let mut a = app();
            let s = solid(&mut a, r#"{"kind":"cylinder","radius":2,"height":10}"#);
            solid(&mut a, r#"{"kind":"box","dx":4,"dy":3,"dz":10}"#);
            let all = [s, fresh(&mut a)];
            // Placed far along the cut: its drawn size is no limit.
            clip(&mut a, "Side", &upright(5000.0));
            if clipped {
                typed(&mut a, "ClippingSections\n\n");
            } else {
                select(&mut a, &all);
                typed(&mut a, "Section\n-9,1,0\n9,1,0\n\n");
            }
            let c: Vec<_> = (a.scene.doc.objects.iter())
                .filter_map(|o| match &o.geometry {
                    Geometry::Curve(c) => Some(c.clone()),
                    _ => None,
                })
                .collect();
            (c, last(&a))
        };
        let (ours, said) = run(true);
        let (theirs, _) = run(false);
        assert_eq!(ours.len(), 2, "{said}");
        let corners = |cs: &[crate::document::NurbsCurve]| {
            let mut p: Vec<[i64; 3]> = (cs.iter())
                .flat_map(|c| c.cvs.chunks(4))
                .map(|q| std::array::from_fn(|i| (q[i] / q[3] * 1e6).round() as i64))
                .collect();
            p.sort_unstable();
            p.dedup();
            p
        };
        assert_eq!(corners(&ours), corners(&theirs));
        assert!(said.starts_with("ClippingSections: created 2 curve(s)"));
    }

    /// An upright clipping plane through y = 1, placed at `x`.
    #[cfg(feature = "exact")]
    fn upright(x: f64) -> ClippingPlane {
        ClippingPlane {
            plane: [
                [x, 1.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, -1.0, 0.0],
            ],
            ..level(0.0)
        }
    }

    /// Two crossing planes, one of them clipping only the first solid: a solid that a
    /// plane does not clip gets no curve from it, and the planes do not cut each other.
    #[cfg(feature = "exact")]
    #[test]
    fn spared_solids_and_other_clipping_planes_are_not_cut() {
        let mut a = app();
        let first = solid(&mut a, r#"{"kind":"box","dx":4,"dy":3,"dz":10}"#);
        solid(&mut a, r#"{"kind":"cylinder","radius":2,"height":10}"#);
        let only = Participation {
            enabled: true,
            exclusion: false,
            objects: vec![first],
            layers: Vec::new(),
        };
        let wide = [-20.0, 20.0, -20.0, 20.0];
        let low = ClippingPlane {
            participation: only,
            extents: wide,
            ..level(3.0)
        };
        clip(&mut a, "Low", &low);
        clip(
            &mut a,
            "Side",
            &ClippingPlane {
                extents: wide,
                ..upright(0.0)
            },
        );
        typed(&mut a, "ClippingSections\n\n");
        assert_eq!(
            last(&a),
            "ClippingSections: created 3 curve(s) and 0 point(s) on 2 plane(s)"
        );
    }

    /// Where views fill the cut, the missing hatch is named, unless only curves are
    /// asked for.
    #[cfg(feature = "exact")]
    #[test]
    fn a_fill_that_is_not_made_is_named() {
        for (style, output, named) in [
            (None, "All", false),
            (Some(hd::SectionStyle::default()), "All", true),
            (Some(hd::SectionStyle::default()), "CurvesOnly", false),
            (
                Some(hd::SectionStyle {
                    fill: crate::special::FILL_NONE,
                    ..Default::default()
                }),
                "All",
                false,
            ),
        ] {
            let mut a = app();
            solid(&mut a, r#"{"kind":"box","dx":4,"dy":3,"dz":10}"#);
            let id = clip(&mut a, "Low", &level(3.0));
            if let Some(s) = &style {
                let h = a.history.authority.as_mut().unwrap();
                h.step("style", |t| {
                    t.set_object_section_style(
                        id,
                        crate::special::SECTION_FROM_OBJECT,
                        Some(s.clone()),
                    )
                })
                .unwrap();
                fresh(&mut a);
            }
            typed(&mut a, &format!("ClippingSections\nOutput={output}\n\n"));
            assert!(said(&a, "created 1 curve(s)"), "{}", last(&a));
            let note = said(&a, "section fills are not made as hatches yet");
            assert_eq!(note, named, "{style:?} {output}: {}", last(&a));
        }
    }
}
