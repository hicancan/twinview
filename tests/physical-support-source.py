"""Independently capture the assigned source footprint during a real build.

Usage (with the site's source adapter already importable):
  python tests/physical-support-source.py SOURCE.wkb src.twin --out PACK
Then pass --domain-wkb SOURCE.wkb to physical-support-audit.py. This does
not serialize or add an alternate collision path to production.
"""
from pathlib import Path
import sys,runpy
import shapely as sh
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'compile'/'src'))
from twinview_compile import physical_support as phys
old=phys._surface
dest=Path(sys.argv[1])
def capture(domain,facets,wet,blocked,overrides):
    facets=list(facets)
    known=sh.union_all([p for p,_ in facets]).intersection(domain)
    holes=sh.union_all([v['hole'] for _,v in overrides])
    ordinary=known.difference(sh.union_all([wet,blocked,holes]))
    explicit=[]
    for kind,v in overrides:
        clip=domain.difference(blocked)
        if kind!='bridge':clip=clip.difference(wet)
        explicit.extend(p.intersection(clip) for p,_ in v['faces'])
    expected=sh.union_all([ordinary,*explicit])
    dest.write_bytes(expected.wkb)
    yield from old(domain,facets,wet,blocked,overrides)
phys._surface=capture
module=sys.argv[2]
sys.argv=sys.argv[2:]
runpy.run_module(module,run_name='__main__')
