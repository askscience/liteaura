# Traveler: the window

`web/plugin.js` (with `web/plugin.css` and `web/mapview.js`) is the Traveler
window, a map to search, plan routes on and drive with. Its default export is
the usual surface `{ name: 'traveler', icon, mount, unmount, getElement,
wireEvents, contextMenu }`. Controls come from `web/ui` (`segmented`,
`searchBar`, `autocomplete`, `toolButton`, `iconButton`, `button`, `chip`,
`listItem`, `toggleRow`, `input`, `emptyState`, `paneStack`, `resizeHandle`,
dialogs); the maneuver icons (`ui/turn-left`, `ui/turn-slight-right`,
`ui/roundabout`, `ui/u-turn`, `ui/merge`, `ui/ramp-left`, `ui/flag`,
`ui/locate`, `ui/route`, `ui/compass`, `ui/swap-vertical`,
`ui/location-arrow`, `ui/ferry`) were added to the catalogue for it. Every
string is in `web/i18n` (26 languages).

The window is a thin client: places, routes, the turn-by-turn guidance and
trips are computed by the server in Rust (see
[the travel domain](../../../docs/core/travel.md)). The window draws what
comes back and sends positions.

## Layout

- **Window bar** (`data-window-bar`): the Explore | Directions | Trips |
  Saved switch (`data-keep`, icons alone in a narrow window or on a phone),
  the place search (Nominatim suggestions as you type; Enter lists every
  match on the map), then Map style and Settings. Below 520 px the search
  shrinks to its magnifier and opens over the sections while used (as
  Reader's). While navigating the bar holds Voice, Route overview and End
  instead.
- **Panel** (left, 360 px, its edge drags from 280 to 560 px, remembered as
  `traveler.panel`) and the **map**. On a phone or in a window up to 700 px
  wide they are a pane stack: the map is the floor and the panel slides over
  it (a section, a search or a place opens it; Back returns to the map).
  With the panel closed, a chosen place shows as a small card over the
  bottom of the map with Directions.
- **Map controls** (right, over the map): point north (while rotated), my
  position, zoom in and out; while navigating, Re-centre after the map was
  moved by hand. MapLibre's attribution is the (i) at the bottom right;
  while the place card shows, it and the controls sit above the card.

## Sections

- **Explore**: category chips (restaurants, cafés, bars, hotels, museums,
  sights, fuel, parking, pharmacies, supermarkets) list the named places
  within 1.5 km of the map centre, as rows and dots on the map; "You are
  here" (the place name of the position, its source and accuracy); recent
  places. A place (from the search, a dot, a long press or right-click,
  another app) opens its card: name, address, distance and coordinates,
  Directions, Start, save (star) and copy coordinates, then Nearby.
- **Directions**: car, bike or on foot; from (empty = your position) and to,
  both with suggestions, and swap; avoid tolls, motorways (car) and ferries.
  Up to three routes, fastest first, each with its time, distance and the
  roads it takes (a tap or a click on the grey line picks it); Start; the
  steps with their maneuver icon and distance. A tap on the map with no
  destination yet sets it.
- **Trips**: New trip (asks the name, starts recording), the list (recording,
  finished, planned). A trip opens with its distance, duration and points,
  End trip or Start recording, and its recorded track on the map.
- **Saved**: places saved with the star (`traveler.places`), and the plans
  and guides the assistant made (the traveler's saved cards, opened in the
  card panel).
- **Settings** (gear): position from Automatic, This device, Computer GPS or
  Set by hand, with the current state; use the map centre as the hand-set
  position, or forget it; map style; distances (auto, kilometres, miles);
  voice guidance.

## Map

`mapview.js` draws OpenFreeMap's vector styles with MapLibre GL
(`web/vendor/maplibre`): **Light** (`positron`), **Dark** (`dark`) and
**Colour** (`liberty`); **Automatic** follows the theme's canvas and changes
with it. Every request goes through `/api/map/vector/` (`transformRequest`
rewrites the style's URLs). Without WebGL it falls back to Leaflet with the
server's raster OSM tiles, dimmed or inverted for Light and Dark. Routes are
drawn in the accent colour (a grey or black accent, as Dusk's, gets route
blue), alternatives in grey, a trip's track in the second accent; the
position is a dot with a cone for the heading and a halo for the accuracy.
The last view is kept in `traveler.view` for the next opening when no
position is known.

## Navigation

Start (from a route, a place card or the assistant) posts
`/api/navigate/guide`; the server keeps the session. Every position goes to
`/api/navigate/progress` (once a second from the computer's GPS, as fast as
the phone gives them), and the answer drives:

- the **banner** over the map: the next maneuver's icon, the distance to it
  and its instruction, "Then" with the following one when it comes soon;
  "Finding a new route" after a detour; "You have arrived" at the end (the
  session ends by itself 15 s later);
- the **summary card** at the bottom left: time left, distance left and the
  arrival time (only the time you arrived once there);
- the **position**: an arrow in the route colour pointing where you go,
  where the server's `position` says (on the route, turned with the road,
  until a detour), kept upright in the tilted map and gliding to each new
  position over 0.9 s instead of jumping;
- the **camera**: following the position, turned to the heading (or the
  route's direction when standing still), tilted, zoomed out at speed; a
  drag stops following until Re-centre;
- the **voice**: the server's `speak` line through `/api/tts` in the
  instructions' language (the browser's speech when that fails), unless
  voice guidance is off;
- the **panel**: the destination and the steps from the current one,
  redrawn each time the next maneuver changes.

`document.body.dataset.travelerNavigating` is `1` while it runs (the
assistant checks it). A reload of the page resumes the session
(`GET /api/navigate/guide`); closing the window ends it.

## Hand-offs and events

`openPluginWith('traveler', args)` (`web/js/travelerLink.js`), on mount or
`plugin:focus`: `{ place }`, `{ directions: { to, from, profile } }`,
`{ navigate }` (the assistant's `navigate_to` session: guidance to its
destination starts at once) and `{ trip }` (from the launcher's search).
Window events: `traveler:preview` (a card shown in the chat marks its
place), `traveler:trip-changed`, `traveler:session-reset`, `gps:update`,
`gps:state`, `theme:change`, `appearance:change`.

Right-click on the map: Directions to here, Directions from here, What's
here?, I am here (the hand-set position); everywhere: Centre on my position
and Map style (End while navigating). A long press on a touch screen shows
the place under the finger.

## Widget

`web/widgets.json` offers one desktop widget, `trip` ("Trip"), drawn by
`web/widget.js` with `web/widget.css` (prefix `traveler-w-`); its strings
are in `web/i18n/<lang>.json` (26 languages, widget keys only). Sizes:

| Size | Shows |
|---|---|
| 2x2 | The active trip's name in the head (or "Traveler"), with the speed as an accent pill while moving; the place name (two lines), its area, and the distance covered today. |
| 4x2 (default) | The place on the left; today's distance, large, on the right with the speed under it while moving. |
| 4x4 | The same on top; under it the last diary entry: its date, title and text (markdown marks dropped), or "No diary entries yet". |

Data, all core routes (the plugin has no HTTP routes of its own):

- `GET /api/trips/active`: the trip's name.
- `GET /api/locations?since=<local midnight, UTC>&limit=2000`: today's
  points; the newest is the position, and the distance is the sum of the
  steps between them (steps under 3 m or over 30 km are GPS noise and left
  out). With no point today, `GET /api/locations?limit=1` gives the last
  one ever, shown with "Last seen 2 hours ago" once older than ten minutes.
- `GET /api/map/reverse`: the place name, cached per ~100 m in memory and
  in `localStorage["traveler.widget.places"]` (40 places), so Nominatim is
  asked only after a real move.
- `GET /api/diary?limit=1`: the last entry, only at 4x4.
- The `gps:update` window events of `web/js/gps.js` (the position the
  window follows, from the device or the computer's GPS): the position and
  the speed between reloads.

Outside navigation each report goes to `POST /api/gps/smooth` first and
the map draws the steady position it answers (no trembling standing still,
no jump on a bad report; see `docs/core/travel.md`).

Where the positions come from: `web/js/gps.js` follows the chosen source
(the phone's GPS on a phone, the computer's gpsd through `GET /api/gps`
elsewhere) while the window is open or a trip is recording, and stores a
point every 30 s while a trip is active. The speed shows when the
newest fix is under three minutes old and faster than about 3 km/h.
Units are formatted by `Intl.NumberFormat` in the user's language.

It reloads every minute while the desktop is visible. A tap anywhere opens
the Traveler window. Empty: "No position yet", with a button that
opens it. No settings.

## Artifact cards

A card is an [`Artifact`](../../../crates/shiny-plugin-sdk/src/artifacts.rs)
rendered inside its owning context and saved to the user's artifact store with
the `plugin: "traveler"` tag. Types: `travel_plan`, `site_info`, `poi_list`,
`route_preview`, `monument_info`, `tour_plan`; optional `days[]`, `route`,
`coordinates`, `geometry`, `narrative` and `theme`.

## See also

- [Plugin UI & theming](../../../PLUGINS.md)
- [Travel domain](../../../docs/core/travel.md)
- [Themes & icons](../../../docs/core/themes-icons.md)
