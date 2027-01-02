// SPDX-License-Identifier: GPL-3.0-or-later
//! Texture coordinates read from the stored openNURBS mesh (narwhal_host ApplyMesh, #1947).
mod common;
use common::require_opennurbs;
use narwhal_host_document::{build, testing, Document, Id};
use std::sync::Arc;

const POINTS: [[f64; 3]; 4] = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
const UV: [[f64; 2]; 4] = [[0., 0.25], [1., -2.], [0.5, 1.], [3.5, 0.75]];

fn with(bytes: Arc<[u8]>) -> (Document, Id) {
    let mut doc = Document::new().unwrap();
    let object = doc.new_object(bytes, doc.current_layer()).unwrap();
    let id = object.id;
    let mut t = doc.begin("object");
    t.add_object(object).unwrap();
    assert!(t.commit());
    (doc, id)
}

/// One per vertex, in order and as stored; a list that does not fit the vertices is none.
#[test]
fn texture_coordinates_are_read_as_stored() {
    if !require_opennurbs() {
        return;
    }
    let plain = build::mesh(&POINTS, &[[0, 1, 2, 3]]).unwrap();
    let read = |bytes: &Arc<[u8]>| {
        let (doc, id) = with(bytes.clone());
        doc.mesh_texture_coordinates(id).unwrap()
    };
    assert_eq!(read(&plain), Vec::<[f64; 2]>::new());
    assert_eq!(read(&testing::mesh_set_texture(&plain, &UV).unwrap()), UV);
    let few = testing::mesh_set_texture(&plain, &UV[..3]).unwrap();
    assert_eq!(read(&few), Vec::<[f64; 2]>::new());

    let (doc, id) = with(build::point([1., 2., 3.]).unwrap());
    assert!(doc.mesh_texture_coordinates(id).is_err());
}

/// The image of an object's texture is found by its file name, also without the folder and
/// in other letters; a texture the file places in its own way says so.
#[test]
fn the_image_texture_of_an_object() {
    if !require_opennurbs() {
        return;
    }
    let (mut doc, id) = with(build::mesh(&POINTS, &[[0, 1, 2, 3]]).unwrap());
    assert_eq!(doc.texture_image(id).unwrap(), None);
    let mut t = doc.begin("texture");
    testing::texture_object(&mut t, id, "C:\\maps\\Brick.PNG", b"image").unwrap();
    assert!(t.commit());
    let found = |doc: &Document| {
        let t = doc.texture_image(id).unwrap().unwrap();
        (t.name.to_string(), t.bytes.map(<[u8]>::to_vec), t.placed)
    };
    let image = Some(b"image".to_vec());
    let name = "C:\\maps\\Brick.PNG".to_string();
    assert_eq!(found(&doc), (name.clone(), image.clone(), false));

    let path = std::env::temp_dir().join(format!("nw-texture-{}.3dm", std::process::id()));
    for how in 0..3 {
        doc.save_3dm_copy(&path).unwrap();
        let (_, bytes, placed) = found(&Document::open_3dm(&path).unwrap());
        assert_eq!((bytes, placed), (image.clone(), false));
        testing::place_textures(&path, how).unwrap();
        assert!(found(&Document::open_3dm(&path).unwrap()).2, "{how}");
    }
    doc.save_3dm_copy(&path).unwrap();
    testing::place_textures(&path, 3).unwrap();
    let (name, bytes, placed) = found(&Document::open_3dm(&path).unwrap());
    assert!(name.ends_with("brick.png"), "{name}");
    assert_eq!((bytes, placed), (image, false));
    std::fs::remove_file(&path).ok();
}
