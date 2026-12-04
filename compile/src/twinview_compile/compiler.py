"""Compile author geometry, reusable components and scene grammar into an NJTS pack."""
from __future__ import annotations
from collections import defaultdict
import json
import math
from pathlib import Path

from shapely.geometry import Point, shape

from . import building as grammar_mod
from .academic import mapped_shells
from .coarse import coarse_parts
from .components import GENERATORS
from .courtyard import courtyard_surfaces
from .forecourt import layout as forecourt_layout
from .gateways import layout as gateway_layout
from .glazing import partition_glass
from .ground import TILE_M, lake_relief, surfaces, tiles
from .road_profiles import append_road_tiles, plan_roads
from .paving import build_paving
from .materials import resolve_wall_tones
from .planting import plant
from .vegetation import vegetation_rows
from .room_windows import WindowRooms
from .site_furniture import campus_letter_sign, sign_alphabet, layout as furniture_layout
from .sports import layout as sport_layout, tiled_faces
from .terrain import Terrain
from .labels import build_labels
from . import doors, entry_transitions, ground_life, world_context
from .pack import COARSE, NONE, Instance, Section, mesh_from, write

CHUNK_M = 128.


def load_json(path: Path):
    return json.loads(path.read_text(encoding='utf-8'))


def resolve(slots: dict, wall: str):
    return {k: (wall if v == '@wall' else v) for k, v in slots.items()}


def compile_scene(*, source, out, layers, forms, origin, crs, local, to_wgs,
                  terrain_builder=None, indoor_anchors=None, storey_resolver=None,
                  site_margin_m=250., label_parts=False, world_report=None, labels=True, door_approaches=None,
                  baked_ground_light=False):
    """Compile a scene from supplied author features and grammar directories.

    `local` converts geometry to local metres; `to_wgs` converts absolute
    projected coordinates to WGS84. Optional dataset callbacks return the
    prepared terrain and indoor anchors without making the compiler import
    any particular map provider. Return the exact emitted manifest.
    """
    source, out = Path(source), Path(out)
    landscape = source / 'landscape'
    rules = load_json(landscape / 'ground.json')
    campus = local(shape(layers['campuses'][0]['geometry']))
    area = campus.buffer(site_margin_m)
    terrain, water_surfaces = terrain_builder(area, rules) if terrain_builder else (Terrain(), [])
    vocabulary = {'materials': load_json(source / 'vocabulary' / 'materials.json'),
                  'components': load_json(source / 'vocabulary' / 'components.json')}
    from .lettering import load as load_signs
    vocabulary['glyphs'] = load_signs(source / 'vocabulary' / 'glyphs', vocabulary['materials'])
    parts_style = next((v['materials'] for v in vocabulary['components'].values()
                        if v['generator'] == 'classroom_doorlight'), {})
    site_frame = parts_style.get('frame', 'tile-white')
    if site_frame not in vocabulary['materials']:
        site_frame = sorted(vocabulary['materials'])[0]
    site_leaf = parts_style.get('leaf', site_frame)
    if site_leaf not in vocabulary['materials']:
        site_leaf = site_frame
    door_style = {'frame': site_frame, 'leaf': site_leaf}
    world_templates = {**GENERATORS, **ground_life.GENERATORS, 'context-pane': world_context.pane}
    presets = source / 'vocabulary' / 'presets.json'
    if presets.is_file():
        vocabulary['components'].update(load_json(presets))
    site_signs = source / 'vocabulary' / 'site-signs.json'
    alphabet = None
    if site_signs.is_file():
        alphabet = sign_alphabet(load_json(site_signs))
        world_templates['campus_letter_sign'] = lambda params: campus_letter_sign(params, alphabet)
    grammars = {g['id']: g for g in (load_json(p) for p in sorted((source / 'buildings').glob('*.json')))}

    from .residence import resolve as resolve_residences
    profiles = source / 'buildings' / '_profiles' / 'residences.json'
    if profiles.exists():
        grammars = resolve_residences(grammars, load_json(profiles))

    grammars = resolve_wall_tones(vocabulary['materials'], grammars)
    masses, form_ids = {}, {}
    mass_labels = {}
    labelled_forms = {fid: label for grammar in grammars.values()
                      for label, ids in grammar.get('observation_parts', {}).items() for fid in ids} if label_parts else {}
    if labelled_forms.keys() - {f['properties']['id'] for f in forms}:
        raise ValueError('an observation part names a missing mapped volume')
    for f in forms:
        p = f['properties']
        g = local(shape(f['geometry']))
        for polygon in getattr(g, 'geoms', [g]):
            mass = polygon, float(p['base']), float(p['top'])
            masses.setdefault(p['building'], []).append(mass)
            form_ids.setdefault(p['building'], {}).setdefault(p['id'], []).append(mass)
            if p['id'] in labelled_forms:
                mass_labels.setdefault(p['building'], {})[mass] = labelled_forms[p['id']]
    records = {f['properties']['id']: f for f in layers['buildings']}
    entrances = {f['properties']['id']: local(shape(f['geometry'])) for f in layers['entrances']}
    rooms = [(f['properties']['id'], f['properties']['parent'], local(shape(f['geometry']))) for f in layers['rooms']]
    plates = {f['properties']['parent']: local(shape(f['geometry'])) for f in layers['floor_plates']}
    cores = defaultdict(list)
    for f in layers['cores']:
        cores[f['properties']['parent']].append(local(shape(f['geometry'])))
    window_rooms = WindowRooms(rooms, plates, cores)
    footprints = {bid: local(shape(f['geometry'])) for bid, f in records.items()}
    centres = {bid: g.centroid.coords[0] for bid, g in footprints.items()}
    base_z = {bid: terrain.grade_range(g)[0] for bid, g in footprints.items()}
    building_ids = sorted(records)
    building_index = {b: i for i, b in enumerate(building_ids)}
    room_ids = sorted(r[0] for r in rooms)
    room_index = {r: i for i, r in enumerate(room_ids)}

    unknown = set(grammars) - set(records)
    if unknown:
        raise SystemExit(f'grammar for buildings the map does not have: {sorted(unknown)}')

    authored_doors = layers.get('doors', [])
    apertures, held_doors = [], {}
    if authored_doors:
        apertures, held_doors = doors.resolve(
            authored_doors, records=records, rooms=rooms, plates=plates, footprints=footprints,
            masses=masses, bases=base_z, terrain=terrain, local=local,
            storeys=storey_resolver or grammar_mod.storeys, approaches=door_approaches,
        )
    exterior_doors = defaultdict(list)
    for row in apertures:
        if 'entrance' in row:
            exterior_doors[row['building']].append(row)
    entries = getattr(terrain, 'entry_transitions', {})
    # 1. build every building with a grammar
    built = {}
    occupied = dict(masses)
    for bid, g in grammars.items():
        if bid not in masses:
            raise SystemExit(f'{bid} has no building_forms masses')
        if g.get('map_clearance'):
            from .public_halls import sheltered_masses
            masses[bid] = sheltered_masses(masses[bid], float(records[bid]['properties']['min_height_m']))
        shells = masses[bid]
        if g.get('shell_profile') == 'mapped-footprint':
            footprint = footprints[bid]
            shells = mapped_shells(bid, footprint, shells, g.get('courtyard_override'))
        occupied[bid] = list(grammar_mod.occupied_volumes(g,shells,form_ids[bid]))
        if front:=g.get('terraced_atrium'):
            from .atrium import occupied_front
            occupied[bid].extend(occupied_front(front,form_ids[bid],entries[front['entry_transition']]))
        built[bid] = grammar_mod.build(g, records[bid]['properties'], shells, entrances, rooms, vocabulary,
                                       form_ids[bid], mass_labels.get(bid, {}) if label_parts else None,
                                       window_rooms=window_rooms, storey_resolver=storey_resolver, entry_transitions=entries)
        if terrain.active and not (g.get('map_clearance') or g.get('mass_finishes')):
            material = g.get('plinth', {}).get('material', 'stone-dark-grey')
            # Keep the decoration on land; no skirt around the lakeside deck or open portal.
            grade_shell = next((p for p,b,t in shells if b <= .01 and t > 2.0), None)
            if grade_shell is not None and terrain.grade_range(grade_shell)[1]-base_z[bid] >= .35:
                terrain.foundation(built[bid].part(material), grade_shell, base_z[bid])

    # 2. authored exceptions reserve their placements before inferred planting
    world_path = landscape / 'world-context.json'
    exterior = world_context.layout(layers, local, campus, area, rules,
                                    load_json(world_path) if world_path.exists() else {}, CHUNK_M,
                                    terrain=terrain if terrain.active else None)
    authored_trees = [(local(shape(f['geometry'])), f['properties'])
                      for f in load_json(landscape / 'trees.geojson')['features']]
    planting = landscape / 'planting.json'
    courtyards = [(bid, local(shape(records[bid]['geometry'])), g['courtyard_planting'])
                  for bid, g in grammars.items() if 'courtyard_planting' in g]
    forecourt_path = landscape / 'forecourts.json'
    plaza_entries = load_json(forecourt_path) if forecourt_path.exists() else []
    forecourts, front_beds = forecourt_layout(layers, local, plaza_entries, rules)
    residence_yards = landscape / 'residence-yards.json'
    residence_beds = []
    if residence_yards.exists():
        from .residence import yards
        residence_beds = yards(layers, local, load_json(residence_yards))
    woodlands = landscape / 'woodlands.json'
    site_path = landscape / 'site-furniture.json'
    furniture_specs = load_json(site_path) if site_path.exists() else []
    landscape_parts, landscape_placements = furniture_layout(
        layers, local, rules, plaza_entries, forecourts, furniture_specs, alphabet=alphabet)
    sport_file = landscape / 'sports.json'
    sports = sport_layout(layers, local, rules, load_json(sport_file) if sport_file.exists() else [])
    landscape_placements.extend(sports.items)
    gate_path = landscape / 'gates.json'
    if gate_path.exists():
        landscape_placements.extend(gateway_layout(layers, local, load_json(gate_path)))
    planting_spec = load_json(planting) if planting.exists() else {}
    inventory_path = landscape / 'vegetation.geojson'
    inventory = load_json(inventory_path) if inventory_path.exists() else None
    if inventory is not None and inventory.get('type') != 'FeatureCollection':
        raise ValueError('vegetation.geojson must be a FeatureCollection')
    vegetation_features = [] if inventory is None else inventory['features']
    vegetation_ids = [row['properties']['id'] for row in vegetation_features]
    if len(set(vegetation_ids)) != len(vegetation_ids):
        raise ValueError('duplicate vegetation id')
    ranked = [row for row in vegetation_features if row['properties']['kind'] != 'wood']
    wooded = [row for row in vegetation_features if row['properties']['kind'] == 'wood']
    mapped_trees, mapped_report = vegetation_rows(
        ranked, layers, local, rules, planting_spec, campus,
        fixed=[pt for pt, _ in authored_trees],
    )
    inferred_trees = plant(layers, local, rules, planting_spec,
                           campus, fixed=[pt for pt, _ in authored_trees + mapped_trees], courtyards=courtyards,
                           front_beds=front_beds, residence_beds=residence_beds, woodlands=load_json(woodlands) if woodlands.exists() else [])
    # Mapped stem/row geometry may refine the old illustrative path. Coarse
    # forest polygons provide no stem evidence, so preserve the reference-
    # calibrated palettes and use area sampling only in their gaps.
    woodland_trees, woodland_report = vegetation_rows(
        wooded, layers, local, rules, planting_spec, campus,
        fixed=[pt for pt, _ in authored_trees + mapped_trees + inferred_trees],
    )
    vegetation_report = {
        'mapped_points': mapped_report['mapped_points'],
        'derived_positions': mapped_report['derived_positions'] + woodland_report['derived_positions'],
        'held_sources': mapped_report['held_sources'] + woodland_report['held_sources'],
        'placements': mapped_report['placements'] + woodland_report['placements'],
        'attribution': mapped_report.get('attribution') or woodland_report.get('attribution', []),
    }
    inventory_placements = set()
    observed_trees = mapped_trees + woodland_trees
    for index, (pt, p) in enumerate(authored_trees + observed_trees + inferred_trees):
        params = {'height_m': float(round(p['height_m'])), 'crown_m': float(round(p['crown_m'])), 'seed': int(p.get('seed', 0)) % 3}
        component = f"tree-{p['species']}" + ('-autumn' if p.get('autumn') else '')
        pl = grammar_mod.Placement(component, params, pt.x, pt.y, 0., p.get('yaw',0.))
        landscape_placements.append(pl)
        if len(authored_trees) <= index < len(authored_trees) + len(observed_trees):
            inventory_placements.add(id(pl))

    life_path = landscape / 'ground-life.json'
    ground_props, flower_faces, life_report = ground_life.lay(
        layers, local, campus, rules, load_json(life_path) if life_path.exists() else {},
        furniture_specs, plaza_entries, forecourts, landscape_placements)
    landscape_placements.extend(ground_props)

    if terrain.active:
        for pl in landscape_placements:
            pl.z += terrain.height(pl.x,pl.y)

    # 3. the palette: each distinct component, parameters and materials once
    def key_of(pl, wall):
        spec = vocabulary['components'][pl.component]
        params = grammar_mod.quantize({**spec['defaults'], **pl.params})
        slots = resolve(spec['materials'], wall)
        if pl.observation_part:
            slots = {slot: f'{material}@{pl.observation_part}' for slot, material in slots.items()}
        return json.dumps([pl.component, params, slots], ensure_ascii=False, sort_keys=True), spec, params, slots
    uses = {}
    keys = {}
    inventory_palettes = set()
    keyed = []                                   # (bid or None, placement, key, chunk anchor)
    for bid, b in built.items():
        for pl in b.placements:
            k = key_of(pl, grammars[bid].get('wall', 'tile-white'))
            keys[k[0]] = k
            uses[k[0]] = uses.get(k[0], 0) + 1; keyed.append((bid, pl, k, centres[bid]))
    for pl, anchor in [*((p,(p.x,p.y)) for p in landscape_placements), *exterior.placements]:
        k = key_of(pl, 'tile-white')
        keys[k[0]] = k
        uses[k[0]] = uses.get(k[0], 0) + 1; keyed.append((None, pl, k, anchor))
        if id(pl) in inventory_placements:
            inventory_palettes.add(k[0])

    # Subobject annotation is orthogonal to appearance. Reserve only aliases
    # actually emitted, and only in a separately requested diagnostic pack.
    if label_parts:
        materials = vocabulary['materials']
        emitted = {m for b in built.values() for m in set(b.unique) | set(b.coarse)}
        emitted.update(m for _, _, _, slots in keys.values() for m in slots.values())
        for m in sorted(emitted):
            if '@' in m:
                base, role = m.rsplit('@', 1)
                materials[m] = {**materials[base], 'source_material': base, 'observation_part': role}
    material_ids = {name: i for i, name in enumerate(sorted(vocabulary['materials']))}
    generated = {}
    def parts_of(k):
        if k[0] not in generated:
            _, spec, params, slots = k
            generated[k[0]] = [(slots[slot], part) for slot, part in world_templates[spec['generator']](params).items() if len(part)]
        return generated[k[0]]

    palette, eager = Section(), Section()
    palette_ids = {}                             # (key, slot index) -> global mesh id
    for k_text in sorted(t for t, n in uses.items()
                         if (n >= 2 or t in inventory_palettes) and keys[t][1].get('delivery') != 'local'):
        k = keys[k_text]
        for s, (material, part) in enumerate(parts_of(k)):
            palette_ids[(k_text, s)] = len(palette.meshes)
            palette.meshes.append(mesh_from(part, material_ids[material], palette=True))
    palette_count = len(palette.meshes)

    # 4. eager: ground tiles and every building's coarse mass
    # A physical flight or ramp owns its footprint before flat surfacing.
    entry_cuts = tuple(e.ground_cut() for e in entries.values())
    roads = plan_roads(layers, local, rules, area, reserved_surfaces=entry_cuts)
    paving = build_paving(layers, local, rules, area, plaza_entries,
                          carriageway=roads.carriageway, reserved_surfaces=entry_cuts)
    roads.exclude_walk(paving.footprint)
    ground = surfaces(layers, local, rules, area, terrain=terrain, separate_owners=True)
    ground += list(courtyard_surfaces(courtyards, rules)) + landscape_parts
    linework = {(material,z) for material,_,z in landscape_parts if material != 'asphalt'}
    ground = entry_transitions.cut_skin(ground, entries)
    physical, covers = {}, {}
    soup = tiles(ground, area.bounds, relief=() if terrain.active else lake_relief(layers, local, rules),
                 linework=linework, terrain=terrain if terrain.active else None, water=water_surfaces,
                 exact_paving=paving, road_footprint=roads.footprint, physical_patches_out=physical,physical_cover_out=covers)
    append_road_tiles(physical,roads.tiled(terrain,TILE_M))
    fabric = roads.footprint
    if water_surfaces:
        from shapely import union_all
        fabric = fabric.difference(union_all([w.polygon for w,_ in water_surfaces]))
    from .road_profiles import _RoadNormals
    normals = _RoadNormals(roads,terrain) if roads.bands else None
    def ground_normal(x,y):
        from shapely.geometry import Point
        if normals is not None and roads.footprint.covers(Point(x,y)):
            return normals.normal(x,y)
        return terrain.normal(x,y) if terrain.active else (0.,0.,1.)
    def ground_height(x,y):
        return (terrain.ground(x,y) if terrain.active else 0.)+roads.surface_offset(x,y)
    from .ground_seams import ground_meshes
    region = getattr(terrain, 'region', None)
    emitted_ground = defaultdict(list) if region is not None else None
    # Preserve source encoding for independent, non-walkable horizontal
    # water meshes. A wall may also be used as a land material, so only the
    # neutral, dedicated water-surface material is bypassed here.
    water_materials = {'water', rules['layers'].get('waters', 'water')} | {s['water_material'] for s in rules.get('lake_relief',{}).values()
                                 if isinstance(s,dict) and 'water_material' in s}
    for center, mesh in ground_meshes(soup, TILE_M, material_ids, fabric=(physical,fabric,covers,ground_height,ground_normal),
                                     independent_materials=water_materials):
        eager.instances.append(Instance(palette_count + len(eager.meshes), *center))
        eager.meshes.append(mesh)
        if emitted_ground is not None:
            tile_key = (math.floor(center[0]/TILE_M), math.floor(center[1]/TILE_M))
            emitted_ground[tile_key].append(mesh.positions + center)
    if region is not None:
        from .regional_terrain import context_meshes
        land_material = rules['layers']['campuses']
        for corner, part in context_meshes(terrain, soup, land_material,
                    water_material=rules['layers']['waters'],reserved_surfaces=entry_cuts,
                    emitted_ground=emitted_ground):
            eager.instances.append(Instance(palette_count + len(eager.meshes), *corner))
            eager.meshes.append(mesh_from(part, material_ids[part.material], corner))
    replaced = defaultdict(set)
    for entry in entries.values():
        # Tight local origin keeps small tread nosings and riser heights precise.
        base = base_z[entry.owner]
        corner = (*entry.frame.xy(entry.toe, (entry.left+entry.right)*.5), base)
        eager.instances.append(Instance(palette_count + len(eager.meshes), *corner))
        eager.meshes.append(mesh_from(entry.pieces(base, terrain=terrain), material_ids[entry.material], corner))
        for fid in entry.replace_forms:
            replaced[entry.owner].update(form_ids[entry.owner][fid])
    facade_cuts = defaultdict(list)
    for bid in building_ids:
        if bid not in masses:
            continue
        g = grammars.get(bid, {})
        body = [m for m in masses[bid] if m not in replaced[bid]]
        coarse = coarse_parts(body, g.get('wall', 'tile-white'), g.get('roof', {}).get('material', 'roof-membrane'),
                              clearance_soffit=g.get('map_clearance', False))
        if rows := exterior_doors.get(bid):
            candidate = coarse_parts(body, g.get('wall', 'tile-white'),
                                     g.get('roof', {}).get('material', 'roof-membrane'),
                                     clearance_soffit=g.get('map_clearance', False),
                                     preserve_openings=True)
            accepted = False
            detail = built[bid].unique if bid in built else None
            for door in rows:
                cut = doors.cut_exterior(candidate, door, base_z[bid])
                fine = doors.cut_exterior(detail, door, base_z[bid]) if detail is not None else None
                if cut is None or (detail is not None and fine is None):
                    held_doors[door['id']] = 'coarse_shell_obstructs_opening' if cut is None else 'detailed_shell_obstructs_opening'
                    continue
                # Keep authored features. Only a decorative generated facade
                # bay may be locally trimmed, never its remainder or the
                # neighbouring material/pane/room identity.
                trims = []
                if bid in built:
                    for pl in built[bid].placements:
                        k = key_of(pl, g.get('wall', 'tile-white'))
                        parts = parts_of(k)
                        if not doors.component_blocks(parts, pl, door, base_z[bid]):
                            continue
                        if k[1]['generator'] not in ('window','curtain_wall','classroom_doorlight','vent_grid','pier'):
                            held_doors[door['id']] = 'unrelated_component_at_opening:' + k[1]['generator']
                            break
                        if any(doors.trim_facade(part, pl, door, base_z[bid]) is None for _,part in parts):
                            held_doors[door['id']] = 'facade_component_outside_verified_reveal:' + k[1]['generator']
                            break
                        trims.append(pl)
                if door['id'] in held_doors:
                    continue
                for pl in trims:
                    facade_cuts[id(pl)].append(door)
                doors.add_architecture(cut, door, base_z[bid], door_style)
                if fine is not None:
                    doors.add_architecture(fine, door, base_z[bid], door_style)
                candidate, detail, accepted = cut, fine, True
            if accepted:
                coarse = candidate
                if bid in built:
                    built[bid].unique = detail
        cx, cy = centres[bid]
        for material, part in sorted(coarse.items()):
            eager.instances.append(Instance(palette_count + len(eager.meshes), cx, cy, base_z[bid], building=building_index[bid], flags=COARSE))
            eager.meshes.append(mesh_from(part, material_ids[material], (cx, cy, 0.), receiver='building'))

    # 5. one 128 m delivery grid for ground detail, buildings, vegetation and props
    chunks = {}
    def chunk_at(x, y):
        key = (math.floor(x / CHUNK_M), math.floor(y / CHUNK_M))
        return chunks.setdefault(key, {'section': Section(), 'buildings': set(), 'content': set()})
    for groups in (tiled_faces(sports.faces + flower_faces, CHUNK_M,
                                terrain if terrain.active else None), exterior.faces):
        for (i,j), parts in sorted(groups.items()):
            cx,cy=(i+.5)*CHUNK_M,(j+.5)*CHUNK_M
            chunk=chunk_at(cx,cy)
            chunk['content'].add('ground')
            section=chunk['section']
            for material,part in sorted(parts.items()):
                section.instances.append(Instance(palette_count+len(section.meshes),cx,cy,0.))
                section.meshes.append(mesh_from(part,material_ids[material],(cx,cy,0.)))
    for (x,y,z),parts in exterior.shells:
        chunk=chunk_at(x,y)
        chunk['content'].add('building')
        section=chunk['section']
        for part in parts:
            section.instances.append(Instance(palette_count+len(section.meshes), x,y,z,
                                              flags=world_context.CONTEXT_BUILDING))
            section.meshes.append(mesh_from(part,material_ids[part.material],(x,y,z)))
    for bid, b in built.items():
        cx, cy = centres[bid]
        ch = chunk_at(cx, cy); ch['buildings'].add(building_index[bid]); ch['content'].add('building')
        for material, part in sorted(b.unique.items()):
            ch['section'].instances.append(Instance(palette_count + len(ch['section'].meshes), cx, cy, base_z[bid], building=building_index[bid]))
            ch['section'].meshes.append(mesh_from(part, material_ids[material], (cx, cy, 0.), receiver='building'))
    for bid, pl, k, anchor in keyed:
        ch = chunk_at(*anchor)
        content = ('building' if bid is not None or pl.component == 'context-pane' else
                   'vegetation' if pl.component.startswith('tree-') else 'prop')
        ch['content'].add(content)
        tag = NONE if bid is None else building_index[bid]
        z = pl.z if bid is None else pl.z + base_z[bid]
        room = room_index.get(pl.room, NONE) if pl.room else NONE
        local_meshes = ch.setdefault('mesh_refs', {})
        flags = world_context.CONTEXT_BUILDING if pl.component == 'context-pane' else 0
        cuts = facade_cuts.get(id(pl))
        def trimmed(part):
            for door in cuts or ():
                part = doors.trim_facade(part, pl, door, base_z[bid])
                if part is None:
                    raise ValueError(f"{door['id']}: partitioned facade fails its verified trim")
            return part
        for s, (material, part) in enumerate(parts_of(k)):
            if pl.pane_rooms and vocabulary['materials'][material].get('emission') == 'room':
                # Only an already divided vertical opening can enter this branch.
                # Store subpanes locally; eager geometry and palette ordering stay identical.
                panes = partition_glass(k[1]['generator'], k[2], part)
                for j, (pane, owner) in enumerate(zip(panes, pl.pane_rooms, strict=True)):
                    if cuts:
                        pane = trimmed(pane)
                        if not len(pane):
                            continue
                    ref = k[0], s, j, id(pl) if cuts else 0
                    if ref not in local_meshes:
                        local_meshes[ref] = palette_count + len(ch['section'].meshes)
                        ch['section'].meshes.append(mesh_from(pane, material_ids[material]))
                    ch['section'].instances.append(Instance(local_meshes[ref], pl.x, pl.y, z, pl.yaw,
                                                             tag, room_index[owner] if owner else NONE))
                continue
            if cuts:
                clipped = trimmed(part)
                if not len(clipped):
                    continue
                mesh = palette_count + len(ch['section'].meshes)
                is_window = k[1]['generator'] in ('window', 'curtain_wall')
                ch['section'].meshes.append(mesh_from(clipped, material_ids[material], receiver='window' if is_window else None))
            elif (k[0], s) in palette_ids:
                mesh = palette_ids[(k[0], s)]
            elif (k[0], s) in local_meshes:
                mesh = local_meshes[k[0], s]
            else:
                mesh = palette_count + len(ch['section'].meshes)
                local_meshes[k[0], s] = mesh
                is_window = k[1]['generator'] in ('window', 'curtain_wall')
                ch['section'].meshes.append(mesh_from(part, material_ids[material], receiver='window' if is_window else None))
            ch['section'].instances.append(Instance(mesh, pl.x, pl.y, z, pl.yaw, tag, room, flags))

    manifest = {
        'crs': crs,
        'origin_easting_northing': list(origin), 'origin_lonlat': [round(v, 7) for v in to_wgs(*origin)],
        'buildings': building_ids, 'rooms': room_ids,
        'place_anchors': indoor_anchors(layers, records, masses, grammars, local, base_z) if indoor_anchors else [],
        'materials': [{'id': name, **vocabulary['materials'][name]} for name in sorted(vocabulary['materials'])],
    }
    if authored_doors:
        apertures = [row for row in apertures if row['id'] not in held_doors]
        frame, leaf = material_ids[door_style['frame']], material_ids[door_style['leaf']]
        manifest['doors'] = {'format': doors.FORMAT, 'materials': {'frame': frame, 'leaf': leaf},
                             'apertures': apertures}
    from .physical_support import append_support
    # Author-identified physical domain only; the visual meshes and material
    # stack above have no role in foot support even before close details load.
    context_solids=[local(shape(f['geometry'])) for f in layers.get('context_buildings',())
                    if float(f['properties'].get('min_height_m',0.) or 0.)<=0]
    # Mapped survey envelopes explicitly retired by an entry are not solids.
    occupied={bid:[v for v in body if v not in replaced.get(bid,())] for bid,body in occupied.items()}
    manifest['ground_support']=append_support(eager,palette_count,terrain=terrain,area=area,
        authored_flat=campus,water=water_surfaces,records=records,footprints=footprints,masses=occupied,
        apertures=[a for a in apertures if a['id'] not in held_doors],entries=entries,bases=base_z,
        bridges=exterior.structural_decks,context=context_solids,
        authored_water=(local(shape(f['geometry'])) for f in layers.get('waters',())))
    if terrain.active:
        manifest['vertical_datum'] = terrain.datum
        if region := getattr(terrain, 'region', None):
            manifest['regional_terrain'] = region.report()
    if baked_ground_light:
        from .baked_light import bake_ground
        solids = ((polygon, base_z[bid] + top)
                  for bid, entries in masses.items() if bid in base_z
                  for polygon, _, top in entries)
        manifest['baked_ground_light'] = bake_ground(campus.bounds, solids, terrain.ground)
    if vegetation_report.get('attribution'):
        manifest['attributions'] = vegetation_report['attribution']
    if labels:
        inverse = lambda x, y: to_wgs(x + origin[0], y + origin[1])
        manifest['labels'] = build_labels(layers, local=local, to_wgs=inverse,
                                          land_height=terrain.ground, water_height=terrain.height)
    ordered = [(f'{i}_{j}', (i * CHUNK_M, j * CHUNK_M, (i + 1) * CHUNK_M, (j + 1) * CHUNK_M), sorted(c['buildings']), c['section'], c['content'])
               for (i, j), c in sorted(chunks.items())]
    size = write(out, manifest, palette, eager, ordered)
    if world_report:
        world_report.parent.mkdir(parents=True, exist_ok=True)
        report = {'context': exterior.report, 'ground': life_report}
        if inventory is not None:
            vegetation_report['legacy_authored_count'] = len(authored_trees)
            vegetation_report['illustrative_count'] = len(inferred_trees)
            report['vegetation'] = vegetation_report
        if authored_doors:
            report['doors'] = doors.report(apertures, held_doors)
        world_report.write_text(json.dumps(report, ensure_ascii=False, indent=2)+'\n', encoding='utf-8')
    instances = sum(len(c[3].instances) for c in ordered)
    uncompressed = sum(r['raw_length'] for r in [manifest['eager'], manifest['palette'], *manifest['chunks']])
    print(f"twin: {len(built)} detailed buildings, {palette_count} palette meshes, {len(ordered)} chunks, "
          f"{instances} chunk instances; compressed eager {manifest['eager']['length']:,} B, "
          f"palette {manifest['palette']['length']:,} B, pack {size:,} B ({uncompressed:,} B decoded)")

    return manifest
