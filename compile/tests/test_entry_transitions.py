import numpy as np
import unittest
from shapely.geometry import Point, box

from twinview_compile.entry_transitions import cut_skin, resolve, tie_to_grade
from twinview_compile.terrain import Terrain


def example(**overrides):
    forms = {'width': ('hall', box(0,-2,2,2)), 'portal': ('hall', box(4,-3,8,3))}
    row = dict(id='example', building='hall', kind='steps', material='stone',
               count=5, rise_m=.14, run_m=.45, landing_m=.65, approach_blend_m=2.,
               nosing_m=.02, facing='W', width_form='width', threshold_form='portal')
    row.update(overrides)
    return resolve([row],forms)


class ExteriorTransitionsTest(unittest.TestCase):
    def test_unique_faces_reach_real_threshold_without_flattening_far_terrain(self):
        arr=example()
        e=arr['example']
        ground=Terrain({(-10.,-10.):0.,(-10.,10.):0.,(12.,-10.):2.,(12.,10.):2.})
        b=box(4.5,-5.,9.,5.)
        outside=[(-9.,0.),(7.,7.),(8.,-6.)]
        samples=[ground.ground(*p) for p in outside]
        datum=ground.grade_range(b)[0]
        tie_to_grade(ground,arr,{'hall':b},[])
        np.testing.assert_allclose([ground.ground(*p) for p in outside],samples)
        np.testing.assert_allclose([ground.ground(e.toe,y) for y in (-2.,0.,2.)],[datum]*3)
        coords,norm,_,_=e.pieces(datum).arrays()
        triangles=coords.reshape(-1,3,3)
        assert set(np.round(triangles[norm[::3,2]>.999,0,2]-datum,4))=={.14,.28,.42,.56,.70}
        np.testing.assert_allclose(triangles[:,:,:2].min(axis=(0,1)),[e.toe,-2.])
        self.assertAlmostEqual(triangles[:,:,2].max(),datum+.7)
        # Only one upward owner beyond the backed leading lip.
        [(m,p,z)]=cut_skin([('grass',box(-10,-8,12,8),0.)],arr)
        assert m=='grass' and z==0
        assert p.contains(Point(e.toe+.02,0))
        assert not p.covers(Point(e.toe+.2,0))
        self.assertAlmostEqual(p.area+e.ground_cut().area,22*16)
        for face in triangles:
            assert np.linalg.norm(np.cross(face[1]-face[0],face[2]-face[0]))>1e-8



    def test_oblique_mapped_frame_does_not_inflate_width_or_replace_a_building(self):
        from shapely.affinity import rotate
        from twinview_compile.entry_transitions import Basis
        from twinview_compile.mesh import Part
        geom=rotate(box(1,2,4,7),35.,origin=(0,0))
        b=Basis.for_facing(55.)
        np.testing.assert_allclose(b.bounds(geom),[1.,2.,4.,7.],atol=1.e-10)
        mesh=Part('stone'); b.slab(mesh,1,2,0,4,7,.1)
        self.assertAlmostEqual(max(abs(geom.boundary.distance(Point(x,y))) for x,y,z in mesh.positions),0.)
        self.assertEqual(example()['example'].replace_forms,())
        with self.assertRaises(ValueError):
            example(replace_forms=['unknown'])
        with self.assertRaises(ValueError):
            example(inward_bearing_deg=25)

    def test_other_authored_transitions_use_same_support_plane(self):
        for kind in ('curb','ramp','threshold'):
            with self.subTest(kind=kind):
                e=example(kind=kind,count=1,rise_m=.08,run_m=1.2,nosing_m=0.)['example']
                p,n,*_=e.pieces(2.).arrays()
                self.assertAlmostEqual(p[:,2].min(),2.)
                self.assertAlmostEqual(p[:,2].max(),2.08)
                if kind=='ramp':
                    inclined=n[(n[:,2]>.90)&(n[:,2]<1-1e-8)]
                    self.assertEqual(len(inclined),6)
                    self.assertAlmostEqual(abs(inclined[0,0]/inclined[0,2]),.08/1.2)
                else:
                    self.assertEqual(set(p[:,2].round(2)),{2.,2.08})

    def test_support_profile_is_the_structural_top_not_the_material_skin(self):
        from dataclasses import replace
        from shapely import union_all
        e=example()['example']; base=-15.05
        a=e.support_profile(base); faces=a['faces']
        def values(p):
            return [z+dx*(p.x-x)+dy*(p.y-y) for g,(x,y,z,dx,dy) in faces if g.covers(p)]
        self.assertTrue(union_all([g for g,_ in faces]).equals_exact(a['hole'],1e-10) or
                        union_all([g for g,_ in faces]).symmetric_difference(a['hole']).area<1e-11)
        self.assertAlmostEqual(sum(g.area for g,_ in faces),a['hole'].area)
        self.assertEqual(len(a['edges']),5)
        # Source datum and toe are not a colour, visual backing or hidden base.
        assert a['hole'].covers(Point(e.toe+.01,0)) and not e.ground_cut().covers(Point(e.toe+.01,0))
        for i,(edge,lo,hi) in enumerate(a['edges']):
            self.assertAlmostEqual(edge.length,4.)
            self.assertAlmostEqual(lo,base+i*.14)
            self.assertAlmostEqual(hi,base+(i+1)*.14)
            station=e.toe+(i+.5)*.45
            self.assertEqual(len(values(Point(station,0))),1)
            self.assertAlmostEqual(values(Point(station,0))[0],base+(i+1)*.14)
        self.assertEqual(values(Point(e.upper+.01,0)),[])
        self.assertEqual(values(Point(e.toe+1,e.left-.01)),[])
        self.assertAlmostEqual(values(Point(e.upper-.1,0))[0],base+.70)
        self.assertEqual(a,replace(e,material='decorative-paint').support_profile(base))
        self.assertEqual(a,replace(e,bevel=.0).support_profile(base))
        self.assertEqual(len(faces),6)  # one complete cap per level and a landing, never a cosmetic bevel
        self.assertTrue(all(plane[3:]==(0.,0.) for _,plane in faces))
        self.assertAlmostEqual(values(Point(e.toe+.002,0))[0],base+.14)
        for invalid in [None,float('nan'),float('inf'),True]:
            with self.assertRaises(ValueError): e.support_profile(invalid)

    def test_ramp_plane_is_in_projected_xy_and_other_levels_are_not_smoothed(self):
        from dataclasses import replace
        from shapely.geometry import Point
        from twinview_compile.entry_transitions import Basis
        base,run,rise=7.,2.5,.17
        for bearing in (0.,35.,121.,271.):
            e=example(kind='ramp',count=1,rise_m=rise,run_m=run,nosing_m=0.)['example']
            e=replace(e,frame=Basis.for_facing(bearing))
            p=e.support_profile(base);self.assertEqual(len(p['faces']),2)
            self.assertEqual(p['edges'],())
            for u in (e.toe+.1,e.toe+run*.5,e.toe+run-.1,e.upper-.05):
                for v in (-1.,0.,1.):
                    x,y=e.frame.xy(u,v)
                    hit=[z+dx*(x-ox)+dy*(y-oy) for g,(ox,oy,z,dx,dy) in p['faces'] if g.contains(Point(x,y))]
                    self.assertEqual(len(hit),1)
                    self.assertAlmostEqual(hit[0],base+min(rise,(u-e.toe)*rise/run))
        for kind in ('steps','curb','threshold'):
            e=example(kind=kind,count=1,rise_m=rise,nosing_m=0.)['example']
            p=e.support_profile(base)
            self.assertEqual(len(p['edges']),1)
            self.assertEqual(p['edges'][0][1:],(base,base+rise))
            self.assertTrue(all(plane[3:]==(0.,0.) for _,plane in p['faces']))
            self.assertTrue(all(plane[2]==base+rise for _,plane in p['faces']))

    def test_bad_dimensions_or_missing_references_are_not_synthesized(self):
        for changes in [{'count':0},{'count':True},{'rise_m':float('nan')},
                        {'kind':'elevator'},{'kind':'curb'},{'threshold_form':'missing'},{'nosing_m':.35}]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                example(**changes)

    def test_only_the_explicit_stack_is_replaced_not_the_real_canopy(self):
        from shapely.geometry import box
        footprint=box(0,-2,2,2)
        forms={'mass':('hall',footprint), 'cap':('hall',footprint),
               'overhang':('hall',box(2,-2,3.5,2)), 'portal':('hall',box(4,-3,8,3))}
        row=dict(id='entrance',building='hall',kind='steps',material='stone',
                 count=6,rise_m=.16,run_m=.45,landing_m=.8,approach_blend_m=2.,
                 nosing_m=.01,facing='W',width_form='mass',threshold_form='portal',
                 replace_forms=['mass','cap'])
        self.assertEqual(resolve([row],forms)['entrance'].replace_forms,('mass','cap'))
        for bad in (['cap','cap'],['mass','overhang'],['unknown'],'cap'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                resolve([{**row,'replace_forms':bad}],forms)

    def test_exposed_stair_cheeks_follow_soil_without_changing_support_or_plan(self):
        e=example()['example']
        t=Terrain({(-10.,-10.):-1.4,(-10.,10.):.4,(12.,-10.):-1.1,(12.,10.):.9})
        reference=e.pieces(0.);joined=e.pieces(0.,terrain=t)
        p,n,*_=joined.arrays();o,m,*_=reference.arrays()
        np.testing.assert_allclose(p[:len(o)],o)
        self.assertGreater(len(p),len(o))
        sides=p[len(o):];self.assertTrue((np.abs(n[len(o):,2])<1.e-9).all())
        self.assertEqual(set(sides[:,1]),{e.left,e.right})
        self.assertTrue((sides[:,2]<=1e-9).all())
        for x,y,z in sides:
            if z < -1.e-6: self.assertAlmostEqual(z,t.ground(x,y))
        self.assertTrue(np.allclose(sides[:,:2].min(axis=0),[e.toe,e.left]))
        self.assertTrue(np.allclose(sides[:,:2].max(axis=0),[e.upper,e.right]))

    def test_cannot_create_support_in_an_occupied_space(self):
        t=Terrain({(-10.,-10.):0.,(-10.,10.):0.,(12.,-10.):2.,(12.,10.):2.})
        with self.assertRaisesRegex(ValueError,'overlap'):
            tie_to_grade(t,example(),{'hall':box(2,-3,9,3)},[])
