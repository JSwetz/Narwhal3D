// SPDX-License-Identifier: GPL-3.0-or-later
//! Squish (#1881) through the command line and the real menus.
use super::super::tests::{app, typed};
use super::*;
use narwhal_host_chrome::content::MenuRow;

fn last(a: &App) -> String {
    a.hud.cmd.transcript().last().cloned().unwrap_or_default()
}

fn steps(a: &App) -> usize {
    a.history.authority.as_ref().unwrap().doc.undo_count()
}

/// `made` typed, then Squish on everything there, with `options` typed first.
fn squished(made: &str, options: &str) -> (App, usize) {
    let mut a = app();
    a.ensure_authority().unwrap();
    a.background_exact = false;
    typed(&mut a, made);
    let n = a.scene.doc.objects.len();
    let before = steps(&a);
    typed(&mut a, "SelNone\nSquish\n");
    typed(&mut a, options);
    a.scene.selected = (0..n as u32).collect();
    typed(&mut a, "\n\n");
    let made = a.scene.doc.objects.len() > n;
    assert_eq!(steps(&a), before + usize::from(made), "{}", last(&a));
    (a, n)
}

/// The object `k` as one untrimmed surface.
fn flat(a: &App, k: usize) -> NurbsSurface {
    match &a.scene.doc.objects[k].geometry {
        Geometry::Brep { faces, edges } if crate::authority::surface_object(faces, edges) => {
            faces[0].surface.clone()
        }
        g => panic!("not one untrimmed surface: {g:?}"),
    }
}

fn number(said: &str, after: &str) -> f64 {
    let t = &said[said.find(after).unwrap_or_else(|| panic!("{said}")) + after.len()..];
    let end = t.find(|c: char| !(c.is_ascii_digit() || ".e-+".contains(c)));
    t[..end.unwrap_or(t.len())].parse().unwrap()
}

#[test]
fn a_cylinder_side_becomes_its_rectangle_exactly() {
    let (mut a, n) = squished("Circle\n0,0,0\n2\nSelAll\nExtrudeCrv\nSolid=No\n3\n", "");
    assert!(last(&a).contains("unrolled exactly"), "{}", last(&a));
    let Geometry::Solid(s) = &a.scene.doc.objects[n].geometry else {
        panic!("an exact result")
    };
    let (lo, hi) = crate::exact::tight_bounds(s).unwrap();
    let mut d = [hi[0] - lo[0], hi[1] - lo[1]];
    d.sort_by(f64::total_cmp);
    assert!((d[0] - 3.0).abs() < 1e-6, "{d:?}");
    assert!((d[1] - 4.0 * std::f64::consts::PI).abs() < 1e-6, "{d:?}");
    assert!(lo[2].abs() < 1e-6 && hi[2].abs() < 1e-6);
    typed(&mut a, "Undo\n");
    assert_eq!(
        a.scene.doc.objects.len(),
        n,
        "one step, and the source stays"
    );
}

#[test]
fn a_sphere_is_flattened_approximately_and_says_by_how_much() {
    let (mut a, n) = squished("Sphere\n0,0,0\n2\n", "");
    let said = last(&a);
    assert!(
        said.starts_with("Squish: flattened 1 object(s): "),
        "{said}"
    );
    assert!(said.contains("flattened APPROXIMATELY"), "{said}");
    let area = number(&said, "area changed by ");
    assert!(area > 0.0 && area < 1.0, "{said}");
    assert!(number(&said, "edge lengths by up to ") > 1.0, "{said}");
    assert!(number(&said, "stretched by up to ") > 10.0, "{said}");
    assert!(number(&said, "compressed by up to ") > 10.0, "{said}");
    assert_eq!(a.scene.doc.objects.len(), n + 1);
    assert!(flat(&a, n).cvs.chunks(4).all(|c| c[2] == 0.0));
    typed(&mut a, "Undo\n");
    assert_eq!(a.scene.doc.objects.len(), n);
}

#[test]
fn options_hold_one_change_back_and_both_refuse() {
    let sphere = "Sphere\n0,0,0\n2\n";
    let (a, _) = squished(sphere, "Stretchable=No\n");
    assert!(
        number(&last(&a), "stretched by up to ") < 50.0,
        "{}",
        last(&a)
    );
    let (a, _) = squished(sphere, "Compressible=No\n");
    assert!(
        number(&last(&a), "compressed by up to ") < 10.0,
        "{}",
        last(&a)
    );
    let (a, n) = squished(sphere, "Stretchable=No\nCompressible=No\n");
    assert!(
        last(&a).contains("cannot be laid flat without stretching or compressing it"),
        "{}",
        last(&a)
    );
    assert_eq!(a.scene.doc.objects.len(), n);

    let mut a = app();
    a.ensure_authority().unwrap();
    typed(&mut a, "Squish\nStretchable=No\n");
    assert_eq!(
        a.exc_prompt().unwrap(),
        "Select surfaces, polysurfaces or meshes to flatten. Press Enter when done \
         ( Stretchable=No  Compressible=Yes  KeepLabels=No ):"
    );
    typed(&mut a, "KeepLabels=Yes\n");
    assert!(
        last(&a).contains("KeepLabels=Yes is not implemented yet"),
        "{}",
        last(&a)
    );
}

/// A point and a quarter of the equator go along; a whole equator crosses the seam, and a
/// point off the sphere is on no surface.
#[test]
fn points_and_curves_on_a_sphere_go_along() {
    let mut a = app();
    a.ensure_authority().unwrap();
    a.background_exact = false;
    typed(&mut a, "Sphere\n0,0,0\n2\nPoint\n0,2,0\nPoint\n0,5,0\n");
    typed(&mut a, "Arc\n0,0,0\n1.2,1.6,0\n60\nCircle\n0,0,0\n2\n");
    let n = a.scene.doc.objects.len();
    assert_eq!(n, 5);
    a.scene.selected = vec![0];
    typed(&mut a, "Squish\n");
    assert!(a
        .exc_prompt()
        .unwrap()
        .starts_with("Select curves and points on"));
    a.scene.selected = vec![1, 2, 3, 4];
    typed(&mut a, "\n");
    let said = last(&a);
    assert!(
        said.contains("carried 1 curve(s) and 1 point(s), 2 left out"),
        "{said}"
    );
    let (mut point, mut curve) = (None, None);
    for o in &a.scene.doc.objects[n..] {
        match &o.geometry {
            Geometry::Point(p) => point = Some(*p),
            Geometry::Curve(c) => curve = Some(c.clone()),
            _ => {}
        }
    }
    let (p, c) = (point.unwrap(), curve.unwrap());
    // The point is on the arc, so it is on the arc's image.
    let near = (0..=2000)
        .map(|k| {
            let (a, b) = (c.knots[c.order - 2], c.knots[c.cvs.len() / 4 - 1]);
            let [q, _] =
                narwhal_pure_core::nearest::Nurbs::new(c.order, &c.knots, &c.cvs, c.rational)
                    .unwrap()
                    .point_and_tangent(a + (b - a) * k as f64 / 2000.0);
            ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt()
        })
        .fold(f64::INFINITY, f64::min);
    assert!(near < 5e-3, "{near}");
}

#[test]
fn a_mesh_keeps_its_faces_and_a_closed_one_is_refused() {
    let mut a = app();
    a.ensure_authority().unwrap();
    a.background_exact = false;
    // Two squares folded at a right angle.
    let vertices = vec![
        [0., 0., 0.],
        [2., 0., 0.],
        [2., 2., 0.],
        [0., 2., 0.],
        [2., 0., 2.],
        [2., 2., 2.],
    ];
    let triangles = vec![[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2]];
    a.history
        .add(
            &mut a.scene.doc,
            Geometry::Mesh {
                vertices,
                triangles,
            },
        )
        .unwrap();
    a.scene.rebuild();
    a.scene.selected = vec![0];
    typed(&mut a, "Squish\n\n");
    let said = last(&a);
    assert!(
        said.contains("every length within the model tolerance"),
        "{said}"
    );
    let Geometry::Mesh {
        vertices,
        triangles,
    } = &a.scene.doc.objects[1].geometry
    else {
        panic!("a mesh stays a mesh")
    };
    assert_eq!(triangles.len(), 4);
    assert!(vertices.iter().all(|p| p[2] == 0.0));
    let d = |i: usize, j: usize| {
        let (p, q) = (vertices[i], vertices[j]);
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt()
    };
    assert!((d(0, 4) - 4.0).abs() < 1e-5 && (d(0, 5) - 20.0_f64.sqrt()).abs() < 1e-5);

    let (a, n) = squished(
        "MeshBox\nXCount=1\nYCount=1\nZCount=1\n0,0,0\n2,2,0\n2\n",
        "",
    );
    assert!(
        last(&a).contains("a closed mesh has to be cut open first"),
        "{}",
        last(&a)
    );
    assert_eq!(a.scene.doc.objects.len(), n);
}

#[test]
fn what_is_not_built_is_refused_by_name() {
    let (a, n) = squished("Circle\n0,0,0\n2\n", "");
    assert!(
        last(&a).contains("not a surface, polysurface or mesh"),
        "{}",
        last(&a)
    );
    assert_eq!(a.scene.doc.objects.len(), n);
    let two = "Sphere\n0,0,0\n2\nBox\n1,-1,-1\n5,1,-1\n2\nSelAll\nBooleanUnion\n";
    let (a, n) = squished(two, "");
    assert_eq!(n, 1, "{:?}", a.hud.cmd.transcript());
    assert!(
        last(&a).contains("polysurfaces with a face that does not unroll are not implemented yet"),
        "{}",
        last(&a)
    );
    assert_eq!(a.scene.doc.objects.len(), n);
    assert!(
        last(&a).starts_with("Squish: nothing was flattened"),
        "{}",
        last(&a)
    );
    // Its faces on their own: the plane ones unroll, the cut sphere is trimmed.
    let (a, n) = squished(&format!("{two}SelAll\nExplode\n"), "");
    assert_eq!(n, 6, "{:?}", a.hud.cmd.transcript());
    assert!(last(&a).contains("flattened 5 object(s)"), "{}", last(&a));
    assert!(
        last(&a).contains("trimmed surfaces that do not unroll are not implemented yet"),
        "{}",
        last(&a)
    );
}

/// Surface > Surface Edit Tools > Squish exists once and is enabled; the command has a help line.
#[test]
fn squish_is_on_the_surface_menu_and_has_a_help_line() {
    let mut a = app();
    a.enable_chrome().unwrap();
    let menus = a.hud.chrome.as_ref().expect("chrome on").menus();
    let (_, menu) = menus.iter().find(|(m, _)| m == "Surface").expect("Surface");
    let rows = (menu.iter())
        .find_map(|r| match r {
            MenuRow::Submenu { label, rows, .. } if label == "Surface Edit Tools" => Some(rows),
            _ => None,
        })
        .expect("Surface Edit Tools");
    let found: Vec<_> = (rows.iter())
        .filter_map(|r| match r {
            MenuRow::Item {
                label,
                command: Some(c),
                enabled,
            } if c == "squish" => Some((label.as_str(), *enabled)),
            _ => None,
        })
        .collect();
    assert_eq!(found, [("Squish", true)]);
    let help = crate::help_lines::HELP.iter().find(|(n, _)| *n == "Squish");
    assert!(help.is_some_and(|(_, line)| line.contains("approximately")));
}
