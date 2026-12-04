"""Resolved metric geometry for authored exterior changes of level.

The source owns dimensions and references an existing footprint/threshold. The
same frozen transition supplies the approach's grade, the visible dry faces and
any entrance decorations. No step count, slope or accessible route comes from a
raster, a routing tag or an implied door connection.
"""
from __future__ import annotations

from dataclasses import dataclass
import math

from shapely.geometry import LineString, Polygon
from shapely.ops import unary_union

from .mesh import Part, box
from .terrain import GradeTie


@dataclass(frozen=True)
class Basis:
    """Positive U points uphill/inwards; positive V is its left."""
    u: tuple
    v: tuple

    @classmethod
    def for_facing(cls, facing):
        inward = {'W': (1., 0.), 'S': (0., 1.), 'E': (-1., 0.), 'N': (0., -1.)}
        if isinstance(facing, str) and facing in inward:
            a,b = inward[facing]
        elif type(facing) in (float,int) and math.isfinite(facing) and 0 <= facing < 360:
            # Positive-U azimuth clockwise from projected north (not a facade's outward bearing).
            theta=math.radians(facing)
            a,b=math.sin(theta),math.cos(theta)
        else:
            raise ValueError('invalid transition facing')
        return cls((a,b),(-b,a))

    def xy(self,u,v):
        return self.u[0]*u+self.v[0]*v,self.u[1]*u+self.v[1]*v

    def bounds(self,g):
        if g.is_empty or g.geom_type not in ('Polygon','MultiPolygon'):
            raise ValueError('entry form must have a mapped planar footprint')
        coords = list(g.convex_hull.exterior.coords)
        uv = [(x*self.u[0]+y*self.u[1],x*self.v[0]+y*self.v[1]) for x,y in coords]
        return min(k[0] for k in uv),min(k[1] for k in uv),max(k[0] for k in uv),max(k[1] for k in uv)

    def poly(self,u0,v0,u1,v1):
        return Polygon([self.xy(u0,v0),self.xy(u1,v0),self.xy(u1,v1),self.xy(u0,v1)])

    def slab(self,part,u0,v0,z0,u1,v1,z1,*,underside=False):
        if self.u[0] == 0 or self.u[1] == 0:
            a,b=self.xy(u0,v0); c,d=self.xy(u1,v1)
            box(part,min(a,c),min(b,d),z0,max(a,c),max(b,d),z1,bottom=underside)
        else:
            # Build in U/V to retain the rotation, rather than using an axis-aligned box.
            start=len(part.positions)
            box(part,u0,v0,z0,u1,v1,z1,bottom=underside)
            part.positions[start:]=[(*self.xy(u,v),z) for u,v,z in part.positions[start:]]


def _span(s,k,limit=100., allow_zero=False):
    n = s[k]
    if type(n) not in (int,float) or not math.isfinite(n) or n>limit or n<0 or (n==0 and not allow_zero):
        raise ValueError(f'invalid entry dimension: {k}')
    return float(n)


@dataclass(frozen=True)
class Transition:
    id: str
    owner: str
    kind: str
    material: str
    replace_forms: tuple[str,...]  # all explicitly superseded layers, including any mapped cap
    frame: Basis
    left: float
    right: float
    upper: float       # plane of existing portal (metres in the frame)
    tiers: int
    rise: float        # height per level, metres above owning building base
    run: float
    landing: float
    blend: float
    bevel: float

    @property
    def toe(self):
        return self.upper-self.landing-self.tiers*self.run

    @property
    def floor(self):
        return self.tiers*self.rise

    @property
    def area(self):
        return self.frame.poly(self.toe,self.left,self.upper,self.right)

    @property
    def core(self):
        # Half a metre of ordinary existing approach is set to the structural
        # foot datum. The rest of the local join eases into the unmodified TIN.
        return self.frame.poly(self.toe-.50,self.left,self.toe+.05,self.right)

    def ground_cut(self):
        # Leave 5 cm of soil just below the first lip, to back differently
        # quantized terrain tiles. There is no continuous dry floor beneath
        # the flight or a route through its sides.
        return self.frame.poly(self.toe+.05,self.left,self.upper,self.right)

    def _sections(self, *, display=False):
        """Ordered structural top strips: u0, u1, z0, z1, lower lip (or None).

        Z is relative to the registered building base. Unequal elevations on
        neighbouring boundaries are intentional risers, not interpolation knots.
        Paint, skirt depths, soil backing and glazing are not part of this list.
        The unmeasured cosmetic nosing is only a visual subdivision of a tread.
        """
        if self.kind == 'ramp':
            yield self.toe,self.toe+self.run,0.,self.rise,None
        else:
            for i in range(self.tiers):
                a=self.toe+i*self.run
                b=self.toe+(i+1)*self.run
                z=(i+1)*self.rise
                if display and self.bevel:
                    lip=z-self.bevel*.5
                    yield a,a+self.bevel,lip,z,i*self.rise
                    yield a+self.bevel,b,z,z,None
                else:
                    yield a,b,z,z,i*self.rise
        yield self.upper-self.landing,self.upper,self.floor,self.floor,None

    def support_profile(self, base_z):
        """A physical replacement domain and its explicit affine top surfaces.

        Coordinates are projected site-local metres, Z in the same absolute
        vertical datum as the ordinary walk field. A face is (polygon, plane);
        a plane (ox, oy, oz, dx, dy) means z=oz+dx*(x-ox)+dy*(y-oy).
        At a discontinuity the higher of the two boundary values is the top;
        do not average, bridge or smooth across a vertical riser. The optional
        edges are (LineString, lower_z, upper_z); never add them as supports.
        """
        if isinstance(base_z,bool) or not isinstance(base_z,(int,float)) or not math.isfinite(base_z):
            raise ValueError('exterior transition needs a finite physical datum')
        faces=[]; edges=[]
        for a,b,za,zb,lip in self._sections():
            x,y=self.frame.xy(a,self.left)
            slope=(zb-za)/(b-a)
            plane=(x,y,base_z+za,slope*self.frame.u[0],slope*self.frame.u[1])
            faces.append((self.frame.poly(a,self.left,b,self.right),plane))
            if lip is not None:
                edges.append((LineString([(x,y),self.frame.xy(a,self.right)]),base_z+lip,base_z+za))
        # No 5-cm visual backing: ordinary support is replaced to the exact toe.
        # A full exterior flight alone does not establish a door opening/clearance.
        return {'hole': self.area, 'faces': tuple(faces), 'edges': tuple(edges)}

    def pieces(self, base, *, terrain=None):
        """One exterior object, with upward faces (dry support) and visible risers.

        Weld each station to the preceding one. Only exposed side and front faces,
        not 36 solid boxes with identical internal faces. Short nosings are five
        millimetres deep vertically per centimetre of authored horizontal bevel;
        this is a geometric model of the mapped profile, not a separate walk mesh.
        """
        out=Part(self.material)
        left,right=self.left,self.right
        def face(positions):
            xyz=[(*self.frame.xy(u,v),base+z) for u,v,z in positions]
            us=[p[0] for p in positions]; vs=[p[1] for p in positions]
            if max(us)-min(us)<1e-8: uvs=[(v,z) for _,v,z in positions]
            elif max(vs)-min(vs)<1e-8: uvs=[(u,z) for u,_,z in positions]
            else: uvs=[(u,v) for u,v,_ in positions]
            if len(positions)==4: out.quad(*xyz,*uvs)
            else: out.tri(*xyz,*uvs)

        def strip(a,b,za,zb):
            if b<=a: return
            face([(a,left,za),(b,left,zb),(b,right,zb),(a,right,za)])
            for v,rev in ((left,False),(right,True)):
                side=[(a,v,0.),(b,v,0.),(b,v,zb),(a,v,za)]
                if za==0: side=side[:3]
                if rev: side.reverse()
                face(side)
        for a,b,za,zb,lip in self._sections(display=True):
            if lip is not None:
                face([(a,right,lip),(a,left,lip),(a,left,za),(a,right,za)])
            strip(a,b,za,zb)
        if terrain is not None and terrain.active:
            # The existing outer stair cheek stops against soil, not in midair.
            # Only vertical faces from base down to the actual terrain are added;
            # never add a cap, enlarge the footprint or close the portal behind it.
            for v, reverse in ((left,False),(right,True)):
                line=LineString([self.frame.xy(self.toe,v),self.frame.xy(self.upper,v)])
                nodes=terrain.edge_points(line)
                for (x,y),(xx,yy) in zip(nodes,nodes[1:]):
                    u=x*self.frame.u[0]+y*self.frame.u[1]
                    w=xx*self.frame.u[0]+yy*self.frame.u[1]
                    h=terrain.ground(x,y)-base; k=terrain.ground(xx,yy)-base
                    if min(h,k) >= -1e-6: continue
                    if max(h,k)>0:
                        crossing=u+(w-u)*h/(h-k)
                        if h>0: u,h=crossing,0.
                        else: w,k=crossing,0.
                    boundary=[(u,v,h),(w,v,k),(w,v,0.),(u,v,0.)]
                    if abs(h)<1e-6: boundary=boundary[:3]
                    elif abs(k)<1e-6: boundary=[boundary[0],boundary[1],boundary[3]]
                    if reverse: boundary.reverse()
                    face(boundary)
        return out


def resolve(rows, forms):
    """forms: form id -> (building id, polygon); one owner, two mapped envelopes."""
    if not isinstance(rows,list) or len(rows)>1024: raise ValueError('invalid exterior transition registry')
    result={}
    for s in rows:
        ident,owner,kind = s['id'], s['building'], s['kind']
        if not all(isinstance(k,str) and k for k in (ident,owner,s['material'])) or ident in result:
            raise ValueError('invalid exterior transition identity')
        if kind not in ('steps','curb','ramp','threshold'): raise ValueError('unknown exterior transition kind')
        count=s['count']
        if type(count) is not int or not 1<=count<=128 or (kind!='steps' and count!=1):
            raise ValueError('invalid exterior transition count')
        rise,run=_span(s,'rise_m',2. if kind=='ramp' else .40),_span(s,'run_m')
        landing=_span(s,'landing_m'); blend=_span(s,'approach_blend_m',20.)
        bevel=_span(s,'nosing_m',.1,allow_zero=True)
        if bevel>=min(run/4,rise/2) or (kind=='ramp' and bevel):
            raise ValueError('invalid exterior transition nosing')
        if ('facing' in s) == ('inward_bearing_deg' in s):
            raise ValueError('supply a facade facing or an inward bearing, not both')
        frame=Basis.for_facing(s.get('facing',s.get('inward_bearing_deg')))
        for key in ('width_form','threshold_form'):
            if s[key] not in forms or forms[s[key]][0]!=owner:
                raise ValueError(f'{ident}: unknown or unrelated {key}')
        superseded=s.get('replace_forms',[])
        if ('replace_form' in s or not isinstance(superseded,list) or len(superseded)>16
                or not all(isinstance(f,str) for f in superseded) or len(set(superseded))!=len(superseded)):
            raise ValueError('invalid explicit coarse replacement list')
        width_mask=forms[s['width_form']][1].buffer(.001)
        for fid in superseded:
            if fid not in forms or forms[fid][0]!=owner or not width_mask.covers(forms[fid][1]):
                raise ValueError(f'{ident}: replacement outside authored footprint: {fid}')
        width=frame.bounds(forms[s['width_form']][1]); end=frame.bounds(forms[s['threshold_form']][1])
        row=Transition(ident,owner,kind,s['material'],tuple(superseded),frame,width[1],width[3],end[0],
                       count,rise,run,landing,blend,bevel)
        if (not .2<=row.right-row.left<=100. or row.area.area>2500.
                or any(row.area.intersection(other.area).area>1e-6 for other in result.values())):
            raise ValueError('unsupported or overlapping exterior transition envelope')
        result[ident]=row
    return result


def tie_to_grade(terrain, entries, footprints, waters):
    """Resolve source Z and bind each toe into the *same* finite ground mesh."""
    if entries and not terrain.active: raise ValueError('an exterior transition needs a terrain datum')
    protected = unary_union([*footprints.values(), *(w.polygon for w,_ in waters)])
    bases={key:terrain.grade_range(footprints[e.owner])[0] for key,e in entries.items()}
    for key,e in entries.items():
        if e.area.intersection(protected).area>1e-6 or e.core.buffer(e.blend).intersection(protected).area>1e-6:
            raise ValueError(f'{key}: exterior surface or approach overlaps building/water')
        terrain.constrain(GradeTie(e.core,bases[key],e.blend),protected)
        protected=protected.union(e.area)
    terrain.entry_transitions = entries


def cut_skin(pieces, entries):
    if not entries: return pieces
    cut=unary_union([e.ground_cut() for e in entries.values()])
    return [(m,g.difference(cut) if g.intersects(cut) else g,z) for m,g,z in pieces]
