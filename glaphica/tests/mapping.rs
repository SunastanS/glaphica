use std::sync::Arc;

use glaphica_render::geometry::{MeshMap, MeshVersion, Point, PointMapping, map_path, map_point};

fn overlap(top: [Point; 3]) -> Arc<MeshMap> {
    Arc::new(
        MeshMap::new(
            Arc::new(MeshVersion {
                positions: vec![
                    [0.0, 0.0],
                    [16.0, 0.0],
                    [0.0, 16.0],
                    [20.0, 0.0],
                    [24.0, 0.0],
                    [22.0, 4.0],
                ],
                triangles: vec![[0, 1, 2], [3, 4, 5]],
            }),
            vec![[0.0, 0.0], [16.0, 0.0], [0.0, 16.0], top[0], top[1], top[2]],
        )
        .unwrap(),
    )
}

fn assert_points(actual: &[Point], expected: &[Point]) {
    assert_eq!(actual.len(), expected.len(), "path: {actual:?}");
    for (actual, expected) in actual.iter().zip(expected) {
        for axis in 0..2 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 0.0001,
                "actual {actual:?}, expected {expected:?}"
            );
        }
    }
}

#[test]
fn crossing_an_unobserved_overlap_never_joins_distant_resource_points() {
    let map = overlap([[4.0, 2.0], [8.0, 2.0], [6.0, 6.0]]);
    let (from, to) = ([1.0, 3.0], [9.0, 3.0]);
    assert_eq!(map.sample(from, true).unwrap().triangle, 0);
    assert_eq!(map.sample(to, true).unwrap().triangle, 0);

    let boundary = map_path(from, [4.5, 3.0], &[map.clone()], |p, _| p);
    assert_eq!(boundary.len(), 1);
    assert_points(&boundary[0], &[[1.0, 3.0], [4.5, 3.0]]);
    assert_points(
        &[map_point([4.5, 3.0], &[map.clone()]).unwrap()],
        &[[20.5, 1.0]],
    );

    // No input event lands on the small foreground triangle.
    let paths = map_path(from, to, &[map], |p, _| p);
    assert_eq!(paths.len(), 3);
    assert_points(&paths[0], &[[1.0, 3.0], [4.5, 3.0]]);
    assert_points(&paths[1], &[[20.5, 1.0], [23.5, 1.0]]);
    assert_points(&paths[2], &[[7.5, 3.0], [9.0, 3.0]]);

    let folded = overlap([[8.0, 2.0], [4.0, 2.0], [6.0, 6.0]]);
    let visible = folded.sample([6.0, 3.0], false).unwrap();
    assert_eq!(visible.triangle, 1);
    assert_points(&[visible.position], &[[22.0, 1.0]]);
    assert!(folded.sample([6.0, 3.0], true).is_none());
    assert!(map_point([6.0, 3.0], &[folded.clone()]).is_none());
    let paths = map_path(from, to, &[folded], |p, _| p);
    assert_eq!(paths.len(), 2);
    assert_points(&paths[0], &[[1.0, 3.0], [4.5, 3.0]]);
    assert_points(&paths[1], &[[7.5, 3.0], [9.0, 3.0]]);
}

#[test]
fn nested_mirrors_use_total_document_handedness() {
    let mirror = Arc::new(
        MeshMap::quad(
            10.0,
            10.0,
            [[10.0, 0.0], [0.0, 0.0], [0.0, 10.0], [10.0, 10.0]],
        )
        .unwrap(),
    );
    assert!(map_point([2.0, 3.0], &[mirror.clone()]).is_none());
    assert!(map_path([2.0, 3.0], [8.0, 3.0], &[mirror.clone()], |p, _| p).is_empty());

    let chain = [mirror.clone(), mirror];
    assert_points(&[map_point([2.0, 3.0], &chain).unwrap()], &[[2.0, 3.0]]);
    let paths = map_path([2.0, 3.0], [8.0, 3.0], &chain, |p, _| p);
    assert_eq!(paths.len(), 1);
    assert_points(
        &[paths[0][0], *paths[0].last().unwrap()],
        &[[2.0, 3.0], [8.0, 3.0]],
    );
    assert!(paths[0].iter().all(|point| (point[1] - 3.0).abs() < 0.0001));

    // A mirrored window view is inverted before entering the document chain.
    let screen = [8.0, 3.0];
    let document = [10.0 - screen[0], screen[1]];
    assert_points(&[map_point(document, &chain).unwrap()], &[[2.0, 3.0]]);
    assert_points(&[map_point(document, &[]).unwrap()], &[[2.0, 3.0]]);
}

#[test]
fn collapsed_face_breaks_paths_while_continuous_shared_edges_preserve_them() {
    let collapsed = overlap([[6.0, 1.0], [6.0, 5.0], [6.0, 3.0]]);
    assert!(map_point([6.0, 3.0], &[collapsed.clone()]).is_none());
    assert_eq!(collapsed.sample([6.0, 3.0], false).unwrap().triangle, 0);
    let crossing = map_path([1.0, 3.0], [9.0, 3.0], &[collapsed.clone()], |p, _| p);
    assert_eq!(crossing.len(), 2);
    assert_points(&crossing[0], &[[1.0, 3.0], [6.0, 3.0]]);
    assert_points(&crossing[1], &[[6.0, 3.0], [9.0, 3.0]]);

    let along = map_path([6.0, 0.0], [6.0, 8.0], &[collapsed], |p, _| p);
    assert_eq!(along.len(), 2);
    assert_points(&along[0], &[[6.0, 0.0], [6.0, 1.0]]);
    assert_points(&along[1], &[[6.0, 5.0], [6.0, 8.0]]);

    let bent = Arc::new(
        MeshMap::quad(
            10.0,
            10.0,
            [[0.0, 0.0], [10.0, 0.0], [12.0, 10.0], [0.0, 15.0]],
        )
        .unwrap(),
    );
    let paths = map_path([2.0, 6.0], [10.0, 6.0], &[bent], |p, _| p);
    assert_eq!(paths.len(), 1);
    assert_points(
        &paths[0],
        &[[5.0 / 3.0, 41.0 / 9.0], [6.0, 6.0], [8.8, 6.0]],
    );
}

#[test]
fn prepared_point_mapping_preserves_occlusion_parity_and_translated_boundaries() {
    for top in [
        [[8.0, 2.0], [4.0, 2.0], [6.0, 6.0]],
        [[6.0, 1.0], [6.0, 5.0], [6.0, 3.0]],
    ] {
        let maps = [overlap(top)];
        assert!(PointMapping::new(&maps).map([6.0, 3.0]).is_none());
        assert_eq!(
            PointMapping::new(&maps).map([1.0, 3.0]),
            map_point([1.0, 3.0], &maps)
        );
    }
    let mirror = Arc::new(
        MeshMap::quad(
            10.0,
            10.0,
            [[10.0, 0.0], [0.0, 0.0], [0.0, 10.0], [10.0, 10.0]],
        )
        .unwrap(),
    );
    assert!(
        PointMapping::new(&[mirror.clone()])
            .map([2.0, 3.0])
            .is_none()
    );
    let maps = [mirror.clone(), mirror];
    assert_points(
        &[PointMapping::new(&maps).map([2.0, 3.0]).unwrap()],
        &[[2.0, 3.0]],
    );

    // At this origin f32 still represents half pixels, but affine constants are large.
    let origin = 1_048_576.0_f32;
    let maps = [Arc::new(
        MeshMap::quad(
            8.0,
            8.0,
            [
                [origin, origin],
                [origin + 7.0, origin + 1.0],
                [origin + 10.0, origin + 9.0],
                [origin + 3.0, origin + 8.0],
            ],
        )
        .unwrap(),
    )];
    let prepared = PointMapping::new(&maps);
    for (relative, local) in [
        ([0.0, 0.0], [0.0, 0.0]),
        ([10.0, 9.0], [8.0, 8.0]),
        ([5.0, 4.5], [4.0, 4.0]),
        ([4.0, 6.25], [2.0, 6.0]),
        ([6.0, 2.75], [6.0, 2.0]),
        ([8.5, 5.0], [8.0, 4.0]),
    ] {
        let document = [origin + relative[0], origin + relative[1]];
        let actual = prepared.map(document).unwrap();
        assert_points(&[actual], &[local]);
        assert_points(&[actual], &[map_point(document, &maps).unwrap()]);
    }
    assert!(prepared.map([origin - 0.125, origin + 4.0]).is_none());
}
