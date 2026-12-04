"""Write a tiny synthetic decoder/runtime fixture, with optional paint only.

Physical dry: 0≤x≤12, 0≤y≤4; real wet/open hole x4..5,y1..2; real
0.125 m tread x8..12. A 3 cm render-only strip and a visual patch over
the hole must not change any landed height. Units: local easting/northing.
"""
import argparse
from pathlib import Path
import sys
from shapely.geometry import box
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'compile'/'src'))
from twinview_compile.mesh import Part,flat
from twinview_compile.pack import PHYSICAL_SUPPORT_ONLY as PHYS, Instance,Section,mesh_from,write
p=argparse.ArgumentParser(description=__doc__);p.add_argument('out',type=Path);p.add_argument('--plain',action='store_true');args=p.parse_args()
eager=Section(); origin=(0.,0.,0.)
def add(geom,z,physical):
    part=Part('material');flat(part,geom,z)
    m=mesh_from(part,0,origin);m.position_step_m=1/512 if physical else None
    eager.instances.append(Instance(len(eager.meshes),*origin,flags=PHYS if physical else 0))
    eager.meshes.append(m)
add(box(0,0,8,4).difference(box(4,1,5,2)),0.,True);add(box(8,0,12,4),.125,True)
if not args.plain:
    add(box(2,0,2.15,4),.03,False);add(box(4,1,5,2),.4,False)
manifest={'materials':[{'id':'generic','base_color':'#798070','metallic':0,'roughness':1,'pattern':{'kind':'flat'}}],
          'buildings':[],'rooms':[],'crs':'EPSG:32650','origin_easting_northing':[681692.108,3554893.117],
          'origin_lonlat':[118.92584,32.11578],'ground_support':{'format':'heightfield-walk/1'}}
write(args.out,manifest,Section(),eager,[])
