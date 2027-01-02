// SPDX-License-Identifier: GPL-3.0-or-later
//! ComputeVertexColors (#1948).
use super::super::tests::{app, typed};
use super::*;
use crate::document::encode_png;
use std::sync::Arc;

type Rgb = [u8; 3];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const SQUARE: [[f64; 3]; 4] = [[0., 0., 0.], [1., 0., 0.1], [1., 1., 0.], [0., 1., 1e-9]];

fn heard(a: &App, text: &str) -> bool {
    a.hud.cmd.transcript().iter().any(|l| l.contains(text))
}
fn doc(a: &App) -> &hd::Document {
    &a.history.authority.as_ref().unwrap().doc
}
fn png(w: u32, h: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    encode_png(w, h, pixels.as_flattened()).unwrap()
}
fn square(uv: &[[f64; 2]]) -> Arc<[u8]> {
    let plain = hd::build::mesh(&SQUARE, &[[0, 1, 2, 3]]).unwrap();
    hd::testing::mesh_set_texture(&plain, uv).unwrap()
}
/// Stores `bytes` as an object named `name`, with the image as its texture, and selects it
/// beside what is selected.
fn add(a: &mut App, bytes: Arc<[u8]>, name: &str, image: Option<(&str, &[u8])>) -> hd::Id {
    let auth = a.history.authority.as_mut().unwrap();
    let layer = auth.doc.layers()[0].id;
    let mut object = auth.doc.new_object(bytes, layer).unwrap();
    object.attributes.name = name.into();
    let id = object.id;
    auth.step("Test", |t| {
        t.add_object(object)?;
        match image {
            Some((file, image)) => hd::testing::texture_object(t, id, file, image),
            None => Ok(()),
        }
    })
    .unwrap();
    shown(a);
    id
}
fn shown(a: &mut App) {
    a.history.refresh_all(&mut a.scene.doc).unwrap();
    a.scene.rebuild();
    a.sync();
}
fn select(a: &mut App, ids: &[hd::Id]) {
    let all = a.scene.doc.objects.iter().enumerate();
    let on = all.filter(|(_, o)| ids.contains(&hd::Id(o.id)));
    a.scene.selected = on.map(|(k, _)| k as u32).collect();
    a.sync();
}
fn colors(a: &App, id: hd::Id) -> Vec<Rgb> {
    hd::build::mesh_vertex_colors(&doc(a).geometry_archive(id).unwrap()).unwrap()
}
/// What must stay: the faces, and the bits of every position and texture coordinate.
fn shape(a: &App, id: hd::Id) -> (Vec<[u64; 3]>, Vec<[u32; 4]>, Vec<[f64; 2]>) {
    let (v, f) = doc(a).mesh_faces(id).unwrap();
    let uv = doc(a).mesh_texture_coordinates(id).unwrap();
    (v.iter().map(|p| p.map(f64::to_bits)).collect(), f, uv)
}
fn run(a: &mut App, ids: &[hd::Id]) {
    select(a, ids);
    typed(a, "ComputeVertexColors\n");
}

/// The middle of a pixel gives that pixel: red and blue. Nothing else of the mesh changes,
/// two meshes are one Undo step, and Undo brings back the colours a mesh had.
#[test]
fn meshes_take_the_colours_of_their_image() {
    if !hd::opennurbs_available() {
        return;
    }
    let mut a = app();
    let image = png(2, 1, &[RED, BLUE]);
    let uv = [[0.25, 0.5], [0.75, 0.5], [0.75, 0.1], [0.25, 0.9]];
    let old = hd::build::mesh_with_vertex_colors(&square(&uv), &[[7, 8, 9]; 4]).unwrap();
    let one = add(&mut a, old, "One", Some(("two.png", &image)));
    let two = add(&mut a, square(&uv), "Two", Some(("two.png", &image)));
    let before = [shape(&a, one), shape(&a, two)];
    let steps = doc(&a).undo_count();
    run(&mut a, &[one, two]);
    let want: Vec<Rgb> = vec![[255, 0, 0], [0, 0, 255], [0, 0, 255], [255, 0, 0]];
    assert_eq!((colors(&a, one), colors(&a, two)), (want.clone(), want));
    assert_eq!([shape(&a, one), shape(&a, two)], before);
    assert!(heard(&a, "coloured 4 vertices of 'One' from \"two.png\""));
    assert!(!heard(&a, "transparency"));
    assert_eq!(doc(&a).undo_count(), steps + 1);

    run(&mut a, &[one, two]);
    assert!(heard(&a, "'One' has these vertex colours already"));
    assert_eq!(doc(&a).undo_count(), steps + 1);
    typed(&mut a, "Undo\n");
    assert_eq!(colors(&a, one), [[7, 8, 9]; 4]);
    assert_eq!(colors(&a, two), Vec::<Rgb>::new());
}

/// v runs upwards, places between pixels are blended, the borders are not mixed with the
/// other side, and beyond 0 to 1 the image repeats.
#[test]
fn places_in_the_image() {
    let image = [RED, BLUE, GREEN, WHITE].concat();
    let at = |u: f64, v: f64| color_at([2, 2], &image, [u, v]);
    // The top row is red and blue, the lower one green and white.
    assert_eq!(at(0.25, 0.75), [255, 0, 0]);
    assert_eq!(at(0.75, 0.75), [0, 0, 255]);
    assert_eq!(at(0.25, 0.25), [0, 255, 0]);
    assert_eq!(at(0.75, 0.25), [255, 255, 255]);
    assert_eq!(at(0.5, 0.75), [128, 0, 128]);
    assert_eq!(at(0.25, 0.5), [128, 128, 0]);
    assert_eq!(at(0.375, 0.75), [191, 0, 64]);
    for (u, v, corner) in [
        (0., 1., RED),
        (1., 1., BLUE),
        (0., 0., GREEN),
        (1., 0., WHITE),
    ] {
        assert_eq!(at(u, v), corner[..3], "{u} {v}");
    }
    assert_eq!(at(-0.75, 2.75), [255, 0, 0]);
    assert_eq!(at(3.75, -0.25), [0, 0, 255]);
    assert_eq!(color_at([1, 1], &BLUE, [0.3, 5.9]), [0, 0, 255]);
}

/// The material of the layer counts too, and a transparent image is said to lose that.
#[test]
fn the_image_of_the_layer_and_a_transparent_one() {
    if !hd::opennurbs_available() {
        return;
    }
    let mut a = app();
    let image = png(1, 1, &[[10, 20, 30, 40]]);
    let id = add(
        &mut a,
        square(&[[0.5; 2]; 4]),
        "Glass",
        Some(("g.png", &image)),
    );
    let d = doc(&a);
    let material = d.object_material(id, None).unwrap().unwrap().id;
    let layer = d.object(id).unwrap().attributes.layer;
    let auth = a.history.authority.as_mut().unwrap();
    auth.step("Test", |t| {
        t.set_layer_material(layer, Some(material))?;
        t.set_object_material(id, 0, hd::Id::NIL)
    })
    .unwrap();
    shown(&mut a);
    run(&mut a, &[id]);
    assert_eq!(colors(&a, id), [[10, 20, 30]; 4]);
    assert!(heard(&a, "the image's transparency was left out"));
}

/// What can't be coloured is named and stays; a mesh beside it is done.
#[test]
fn what_has_no_colours_to_take_is_refused_by_name() {
    if !hd::opennurbs_available() {
        return;
    }
    let mut a = app();
    let uv = [[0.5; 2]; 4];
    let image = png(1, 1, &[GREEN]);
    let plain = hd::build::mesh(&SQUARE, &[[0, 1, 2, 3]]).unwrap();
    let point = hd::build::point([1., 2., 3.]).unwrap();
    let odd = [[0.5; 2], [f64::NAN, 0.5], [0.5; 2], [0.5; 2]];
    let bad = [
        add(&mut a, plain, "Plain", Some(("g.png", &image))),
        add(&mut a, square(&uv), "Bare", None),
        add(&mut a, square(&odd), "Odd", Some(("g.png", &image))),
        add(&mut a, square(&uv), "Text", Some(("t.bmp", b"BM no image"))),
        add(&mut a, point, "Dot", None),
    ];
    let good = add(&mut a, square(&uv), "Good", Some(("g.png", &image)));
    let steps = doc(&a).undo_count();
    let held: Vec<_> = bad.iter().map(|id| doc(&a).object(*id).cloned()).collect();
    run(&mut a, &bad);
    for says in [
        "'Plain' has no texture coordinates; not changed",
        "'Bare' has no image texture; not changed",
        "'Odd' has texture coordinates that are not numbers; not changed",
        "'Text' has the image \"t.bmp\", which can't be read: not a PNG or JPEG image",
        "'Dot' is not a mesh; not changed",
    ] {
        assert!(heard(&a, says), "{says}: {:?}", a.hud.cmd.transcript());
    }
    assert_eq!(doc(&a).undo_count(), steps);
    run(&mut a, &[&bad[..], &[good]].concat());
    assert_eq!(colors(&a, good), [[0, 255, 0]; 4]);
    let now: Vec<_> = bad.iter().map(|id| doc(&a).object(*id).cloned()).collect();
    assert_eq!(now, held);
    assert_eq!(doc(&a).undo_count(), steps + 1);
}

/// A texture that the file moves, and an image it only names, are refused by name.
#[test]
fn a_placed_texture_and_a_linked_image_are_refused_by_name() {
    if !hd::opennurbs_available() {
        return;
    }
    let image = png(2, 1, &[RED, BLUE]);
    let mut made = app();
    let uv = square(&[[0.25, 0.5]; 4]);
    add(&mut made, uv, "Wall", Some(("brick.png", &image)));
    let path = std::env::temp_dir().join(format!("nw-vertex-colors-{}.3dm", std::process::id()));
    for (how, says) in [
        (
            0,
            "'Wall' has the texture \"brick.png\" with a placement of its own (not implemented yet)",
        ),
        (
            4,
            "'Wall' has the image \"/elsewhere/other.png\", which is not embedded in the document",
        ),
    ] {
        let d = &mut made.history.authority.as_mut().unwrap().doc;
        d.save_3dm_copy(&path).unwrap();
        hd::testing::place_textures(&path, how).unwrap();
        let mut a = app();
        typed(&mut a, &format!("Open {}\n", path.display()));
        let id = doc(&a).objects().next().unwrap().id;
        let steps = doc(&a).undo_count();
        run(&mut a, &[id]);
        assert!(heard(&a, says), "{:?}", a.hud.cmd.transcript());
        assert_eq!(colors(&a, id), Vec::<Rgb>::new());
        assert_eq!(doc(&a).undo_count(), steps);
    }
    std::fs::remove_file(&path).ok();
}

/// The command line asks for meshes; the help line and an enabled row of the Mesh menu are
/// there.
#[test]
fn the_command_line_help_and_a_menu_reach_it() {
    use narwhal_host_chrome::content::MenuRow;
    fn has(rows: &[MenuRow]) -> bool {
        rows.iter().any(|r| match r {
            MenuRow::Item {
                label,
                command: Some(c),
                enabled: true,
            } => label == "Compute Vertex Colors" && c == "computevertexcolors",
            MenuRow::Submenu { rows, .. } => has(rows),
            _ => false,
        })
    }
    let mut a = app();
    a.enable_chrome().unwrap();
    let menus = a.hud.chrome.as_ref().unwrap().menus();
    let (_, mesh) = menus.iter().find(|(n, _)| *n == "Mesh").unwrap();
    assert!(has(mesh));
    assert!(crate::app::HOST_RUN_COMMANDS.contains(&NAME));
    assert!(crate::app::HOST_DISPATCH_KEYS.contains(&"computevertexcolors"));
    assert!(crate::help_lines::HELP.iter().any(|(k, _)| *k == NAME));
    a.scene.selected.clear();
    typed(&mut a, "ComputeVertexColors\n");
    assert!(
        a.prompt().starts_with("Select meshes to colour"),
        "{}",
        a.prompt()
    );
}
