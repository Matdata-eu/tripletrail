//! The functions of one geometry that a query asks of whole classes, `geof:dimension`,
//! `geof:geometryType`, `geof:isEmpty`, `geof:metricLength` and `geof:metricArea`, on a parsed
//! geometry (#1692): what the registered functions give, without a literal in or out.

use crate::Geom;
use crate::functions::{GEOF, metric_length};
use crate::literal::SurfaceKind;
use geo::HasDimensions;
use geo::dimensions::Dimensions;

/// A function of one geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accessor {
    Dimension,
    GeometryType,
    IsEmpty,
    MetricLength,
    MetricArea,
}

impl Accessor {
    /// The accessor that the function `iri` computes.
    pub fn of(iri: &str) -> Option<Self> {
        Some(match iri.strip_prefix(GEOF)? {
            "dimension" => Self::Dimension,
            "geometryType" => Self::GeometryType,
            "isEmpty" => Self::IsEmpty,
            "metricLength" => Self::MetricLength,
            "metricArea" => Self::MetricArea,
            _ => return None,
        })
    }
}

impl Geom {
    /// `geof:dimension`: -1 for an empty geometry, 3 for a solid.
    pub fn dimension(&self) -> i64 {
        use SurfaceKind as K;
        if let Some(s) = &self.surface {
            return match s.kind {
                _ if s.solid => 3,
                K::Point | K::MultiPoint => 0,
                K::LineString | K::MultiLineString => 1,
                _ => 2,
            };
        }
        match self.geometry.dimensions() {
            Dimensions::Empty => -1,
            Dimensions::ZeroDimensional => 0,
            Dimensions::OneDimensional => 1,
            Dimensions::TwoDimensional => 2,
        }
    }

    /// `geof:geometryType`: the IRI of its Simple Features class.
    pub fn type_iri(&self) -> String {
        let name = match self.surface.as_deref().map(|s| s.kind) {
            Some(SurfaceKind::PolyhedralSurface) => "PolyhedralSurface",
            Some(SurfaceKind::Tin) => "TIN",
            Some(SurfaceKind::Triangle) => "Triangle",
            _ => crate::geosparql11::type_name(&self.geometry),
        };
        format!("{}{name}", crate::geosparql11::SF)
    }

    /// `geof:isEmpty`.
    pub fn is_empty(&self) -> bool {
        self.geometry.is_empty()
    }

    /// `geof:metricLength`, in metres for geographic coordinates, else in the units of the CRS.
    pub fn metric_length(&self) -> f64 {
        metric_length(self)
    }
}
