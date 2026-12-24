// The tools and the core are ES modules (#41); the admin pages are classic scripts. This module
// hands the admin pages what they use of them, on `window`, before they run: the page loads it
// first, and module scripts run in document order with the deferred classic scripts. Only the
// admin UI does this: nothing in core/ or tools/ reads `window` for another module.
import * as Context from "../core/context.js";
import * as Kit from "../core/kit.js";
import * as Forms from "../core/forms.js";
import * as Wkt from "../core/wkt.js";
import * as AI from "../tools/ai.js";
import * as Query from "../tools/query.js";
import * as Map from "../tools/map.js";
import * as Search from "../tools/builder.js";
import * as Explore from "../tools/explore.js";
import * as Api from "../tools/api.js";
import * as GraphQL from "../tools/graphql.js";

Object.assign(window, {
  TripleTrailContext: Context,
  TripleTrailKit: Kit,
  TripleTrailForms: Forms,
  TripleTrailWkt: Wkt,
  TripleTrailAI: AI,
  TripleTrailQuery: Query,
  TripleTrailMap: Map,
  TripleTrailSearch: Search,
  TripleTrailExplore: Explore,
  TripleTrailApi: Api,
  TripleTrailGraphQL: GraphQL,
});
