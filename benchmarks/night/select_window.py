"""Freeze two adjoining modeled classroom panes from a verified v2 campus pack."""
import argparse
import hashlib
from datetime import datetime, timedelta, timezone
import json
import math
from pathlib import Path
import struct
import zlib

import numpy as np


def spans(m, f, where):
    f.seek(where["offset"])
    raw = zlib.decompress(f.read(where["length"]), -zlib.MAX_WBITS)
    if len(raw) != where["raw_length"]:
        raise ValueError("bad packet length")
    if m["format"] != "njupt-twin/2":
        raise ValueError("requires a v2 renderer pack")
    return raw


def glaze(raw, mats):
    _, meshes, instances, vertices, indices = struct.unpack_from("<4s4I", raw)
    v0 = 32 + meshes * 24
    result = []
    for i in range(meshes):
        start, count, _, _, scale, material, _ = struct.unpack_from("<IIIIfHH", raw, 32 + i * 24)
        if mats[material].get("emission") != "room" or not count:
            result.append(None)
            continue
        geo = np.ndarray((count, 3), "<i2", raw, offset=v0 + start * 16, strides=(16, 2)).astype(float)*scale
        norm = np.ndarray((count, 3), "i1", raw, offset=v0 + start * 16 + 6, strides=(16, 1)).astype(float)/127
        normal = norm.mean(axis=0)
        if np.linalg.norm(normal) < .1 or (geo.max(axis=0) - geo.min(axis=0))[2] < .46:
            result.append(None)
            continue
        result.append((geo.mean(axis=0), normal / np.linalg.norm(normal)))
    return result, v0 + vertices * 16 + indices * 4, instances


def rotate(q, p):
    t = 2 * np.cross(q[:3], p)
    return p + q[3]*t + np.cross(q[:3], t)


def unit(a):
    return a / np.linalg.norm(a)


def camera_for(a, b, width, height):
    center = (a[2] + b[2])/2
    n = unit(a[3] + b[3])
    eye = center + n*14 + np.asarray([0., 0., 1.7]) + np.cross(n, [0,0,.94])
    forward = unit(center - eye)
    right = unit(np.cross(forward, [0,0,1]))
    up = np.cross(right, forward)
    R = np.column_stack((right, up, -forward))
    # Stable largest-diagonal branch of matrix-to-quaternion conversion.
    s = np.array([1+R[0,0]-R[1,1]-R[2,2],1-R[0,0]+R[1,1]-R[2,2],
                  1-R[0,0]-R[1,1]+R[2,2],1+np.trace(R)])
    k = int(np.argmax(s))
    q = np.eye(4)[k] * math.sqrt(max(0,s[k]))/2
    d = 4*q[k]
    if k == 3:
        q[:3] = [(R[2,1]-R[1,2])/d,(R[0,2]-R[2,0])/d,(R[1,0]-R[0,1])/d]
    else:
        j,l=(k+1)%3,(k+2)%3
        q[j],q[l],q[3]=(R[j,k]+R[k,j])/d,(R[l,k]+R[k,l])/d,(R[l,j]-R[j,l])/d
    fov = 40.
    focal = height/(2*math.tan(math.radians(fov/2)))
    def box(p):
        delta = p-eye
        depth = float(delta@forward)
        x = round(width/2+focal*float(delta@right)/depth)
        y = round(height/2-focal*float(delta@up)/depth)
        return [x-6,y-6,x+7,y+7]
    return dict(position=eye.tolist(), quaternion=q.tolist(), width=width,
                height=height, fov_v_deg=fov), box(a[2]),box(b[2])


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--pack", required=True, type=Path)
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--building", default="仙林/教3")
    ap.add_argument("--alternate", default=0, type=int)
    ap.add_argument("--schedule", type=Path, help="select a lit/dark pair from this interval-only snapshot")
    ap.add_argument("--time", help="RFC3339 instant used to select a scheduled pair")
    a = ap.parse_args()
    if (a.schedule is None) != (a.time is None) or a.alternate < 0:
        ap.error("--schedule and --time must be provided together and --alternate must be nonnegative")
    active, covered, snapshot = None, None, None
    if a.schedule:
        raw = a.schedule.read_bytes()
        snapshot = hashlib.sha256(raw).hexdigest()
        data = json.loads(raw)
        if data["schema"] != "twinview-room-lights/1" or data["timezone"] != "Asia/Shanghai":
            raise ValueError("expected a China Standard Time room-light snapshot")
        when = datetime.fromisoformat(a.time)
        if when.tzinfo is None:
            raise ValueError("schedule requires an explicit UTC offset")
        local = when.astimezone(timezone(timedelta(hours=8)))
        today, yesterday = local.date(), local.date() - timedelta(days=1)
        if today.isoformat() not in data["days"]:
            raise ValueError("schedule date is not published")
        covered = set(data["rooms"])
        minute = local.hour * 60 + local.minute
        active = set()
        for date, elapsed in ((today, minute), (yesterday, 1440 + minute)):
            for room, intervals in data["days"].get(date.isoformat(), {}).get("occupied", {}).items():
                if any(start <= elapsed < end for start, end in intervals):
                    active.add(room)
    m = json.loads((a.pack/"manifest.json").read_text(encoding="utf-8"))
    bld = m["buildings"].index(a.building)
    all_glass=[]
    with (a.pack/m["pack"]).open("rb") as f:
        payload_hash=hashlib.file_digest(f,"sha256").hexdigest()
        palette,_,_=glaze(spans(m,f,m["palette"]),m["materials"])
        for chunk in m["chunks"]:
            if bld not in chunk["buildings"]:
                continue
            raw=spans(m,f,chunk)
            meshes,offset,count=glaze(raw,m["materials"])
            meshes=palette+meshes
            for ix in range(count):
                x,y,z,qx,qy,qz,qw,mesh,building,room,_=struct.unpack_from("<3f4h4H",raw,offset+ix*32)
                if building!=bld or room==65535 or meshes[mesh] is None:
                    continue
                center,n=meshes[mesh]
                q=unit(np.array([qx,qy,qz,qw],dtype=float))
                p=rotate(q,center)+[x,y,z]
                normal=unit(rotate(q,n))
                if abs(normal[2])<.05:
                    all_glass.append((chunk["id"],room,p,normal))
    eligible=[]
    for i,p in enumerate(all_glass):
        for j,q in enumerate(all_glass[i+1:],i+1):
            dp=q[2]-p[2]
            dist=np.linalg.norm(dp)
            if (q[1]==p[1] or not 2.2<=dist<=8.5 or abs(dp[2])>.11
                    or p[3]@q[3]<.999 or abs(dp@p[3])>.20):
                continue
            # Prefer high wall windows, then closer same-facade room pairs.
            rank=-float((p[2][2]+q[2][2])/2) + .46*abs(float(dist)-3.3)
            if active is not None:
                left, right = m["rooms"][p[1]], m["rooms"][q[1]]
                if not {left, right} <= covered or (left in active) == (right in active):
                    continue
                pair = (i,j) if left in active else (j,i)
            else:
                pair = i,j
            eligible.append((rank,*pair))
    if a.alternate >= len(eligible):
        raise ValueError("no same-facade pane pair for this evidence, time and alternate")
    _,i,j=sorted(eligible)[a.alternate]
    p,q=all_glass[i],all_glass[j]
    camera,pa,pb=camera_for(p,q,1920,1080)
    result=dict(payload_sha256=payload_hash,camera=camera,regions=dict(selected=pa,neighbor=pb),
                room_index=p[1], rooms=[m["rooms"][p[1]],m["rooms"][q[1]]],
                chunk=p[0], campus_m=[p[2].tolist(),q[2].tolist()])
    if snapshot is not None:
        result.update(schedule_sha256=snapshot, instant=a.time, window_samples="scheduled vs published inactive")
    a.out.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")
    print(json.dumps(result,ensure_ascii=False))


if __name__=="__main__":
    main()
