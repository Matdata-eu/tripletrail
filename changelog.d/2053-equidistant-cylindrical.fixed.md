- EPSG:4087 (World Equidistant Cylindrical) and the older EPSG:32662 and 32663 are converted on the
  ellipsoid, as PROJ does. They were converted as on a sphere, 25 km too far north in Belgium. A
  store with geometries in one of them builds its spatial index again at its next open.
