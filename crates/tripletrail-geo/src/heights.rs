//! The heights (Z) of the geometry formats that have them beside WKT: GeoJSON, GML and KML
//! (#2281). A geometry's own coordinates are 2-D, with Z and M beside them ([`Zm`]).

use crate::literal::{Crs, Geom, Zm};
use geo::{Coord, CoordsIter, Geometry, MapCoords};
use oxigraph::model::Term;
use std::cell::{Cell, RefCell};

/// The heights a reader finds, position by position.
#[derive(Default)]
pub(crate) struct Read {
    points: RefCell<Vec<(Coord<f64>, f64)>>,
    flat: Cell<bool>,
}

impl Read {
    /// Notes the height of the position at `c`. One position without a height makes the whole
    /// geometry 2-D.
    pub fn see(&self, c: Coord<f64>, z: Option<f64>) {
        match z {
            Some(z) if z.is_finite() && !self.flat.get() => self.points.borrow_mut().push((c, z)),
            _ => self.flat.set(true),
        }
    }

    /// `geometry` with the heights seen.
    pub fn geom(self, geometry: Geometry<f64>, crs: Crs) -> Geom {
        let points = self.points.into_inner();
        if self.flat.get() || points.is_empty() {
            return Geom::new(geometry, crs);
        }
        let values: Vec<(f64, f64)> = points.iter().map(|(_, z)| (*z, f64::NAN)).collect();
        // A vertical part keeps its true 3-D form, as in WKT: one (x, y) has several heights.
        if geometry.coords_iter().eq(points.iter().map(|(c, _)| *c))
            && crate::literal::z_conflicts(&geometry, &values)
        {
            let z: Vec<f64> = values.iter().map(|v| v.0).collect();
            if let Some(surface) = crate::solid::from_geometry(&geometry, &z) {
                return Geom::from_surface(surface, crs);
            }
        }
        let pairs = points.into_iter().map(|(c, z)| (c, (z, f64::NAN)));
        let zm = Zm::from_pairs(true, false, pairs);
        Geom {
            zm: Some(zm.into()),
            ..Geom::new(geometry, crs)
        }
    }
}

/// The heights a writer takes one by one, in the order of the geometry's coordinates; none for
/// a 2-D geometry.
#[derive(Default)]
pub(crate) struct Write {
    z: Vec<f64>,
    next: Cell<usize>,
}

impl Write {
    /// The heights of `g`. A surface whose 2-D form has other vertices is written in 2-D.
    pub fn of(g: &Geom) -> Self {
        let z: Option<Vec<f64>> = match (&g.surface, &g.zm) {
            (Some(s), _) if s.has_z => {
                let points = || s.patches.iter().flatten().flatten();
                let same = points()
                    .map(|p| Coord { x: p[0], y: p[1] })
                    .eq(g.geometry.coords_iter());
                same.then(|| points().map(|p| p[2]).collect())
            }
            (None, Some(zm)) => Self::beside(&g.geometry, zm),
            _ => None,
        };
        Self::new(z)
    }

    /// The heights that `geometry`, a function's result, takes from the function's inputs.
    pub fn of_result(geometry: &Geometry<f64>) -> Self {
        let zm = crate::literal::recovered_zm(geometry);
        Self::new(zm.and_then(|zm| Self::beside(geometry, &zm)))
    }

    fn new(z: Option<Vec<f64>>) -> Self {
        Self {
            z: z.filter(|z| z.iter().all(|z| z.is_finite()))
                .unwrap_or_default(),
            next: Cell::new(0),
        }
    }

    fn beside(geometry: &Geometry<f64>, zm: &Zm) -> Option<Vec<f64>> {
        zm.has_z.then_some(())?;
        geometry.coords_iter().map(|c| Some(zm.at(c)?.0)).collect()
    }

    pub fn is_3d(&self) -> bool {
        !self.z.is_empty()
    }

    /// The height of the next position.
    pub fn next(&self) -> Option<f64> {
        let i = self.next.get();
        self.next.set(i + 1);
        self.z.get(i).copied()
    }
}

/// `g` with every vertex moved by `f`, which gets and gives X, Y and Z (0 in 2-D, where the
/// result has no Z either). M stays as it is.
pub(crate) fn moved(g: &Geom, f: impl Fn([f64; 3]) -> [f64; 3]) -> Term {
    if let Some(s) = &g.surface {
        let s = s.map(&f);
        return crate::literal::geom_literal(&Geom::from_surface(s, g.crs.clone()));
    }
    let zm = g.zm.as_deref();
    let ordinates = |c: Coord<f64>| zm.and_then(|zm| zm.at(c)).unwrap_or((f64::NAN, f64::NAN));
    let has_z = zm.is_some_and(|zm| zm.has_z);
    let at = |c: Coord<f64>| f([c.x, c.y, if has_z { ordinates(c).0 } else { 0.0 }]);
    let geometry = g.geometry.map_coords(|c| {
        let [x, y, _] = at(c);
        Coord { x, y }
    });
    let zm = zm.map(|zm| {
        let values = g.geometry.coords_iter().map(|c| (at(c)[2], ordinates(c).1));
        Zm::from_coords(&geometry, zm.has_z, zm.has_m, values).into()
    });
    crate::literal::geom_literal(&Geom {
        zm,
        ..Geom::new(geometry, g.crs.clone())
    })
}
