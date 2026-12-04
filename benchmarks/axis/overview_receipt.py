"""Create verifiable provenance and a diagnostic labelled copy of the raw screenshot."""
import argparse
import json
import re
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

from report import read_json, sha256, write_json


def create_receipt(data, fixture, run, renderer_revision):
    manifest = data/"manifest.json"
    pack = data/read_json(manifest)["pack"]
    audit_file = run/"overview-audit.json"
    overview = read_json(audit_file)
    render = read_json(run/"overview-render.json")
    image_path = run/"overview.png"
    label_path = run/"overview-labelled.png"
    with Image.open(image_path) as image:
        raw = image.convert("RGB")
    if list(raw.size) != render["viewport"]:
        raise ValueError("overview image does not match audited viewport")
    annotated = Image.new("RGB",(raw.width,raw.height+42),"#18202a")
    annotated.paste(raw,(0,0))
    draw = ImageDraw.Draw(annotated)
    try:
        font = ImageFont.truetype("DejaVuSans.ttf",16)
    except OSError:
        font = ImageFont.load_default()
    names = {"丁山":"Ding Shan","羊山":"Yang Shan"}
    palette = ["#ffdb52","#98f0ff","#aae986","#f79ac6"]
    for i, f in enumerate(overview["footprints"]):
        name = names.get(f["name"],f["name"])
        color = palette[i%len(palette)]
        lb = [round(v) for v in f["screen_box_px"]]
        sample_x,sample_y = f["source_anchor_on_pack_px"]
        draw.rectangle(lb,outline=color,width=2)
        draw.line((sample_x-6,sample_y,sample_x+6,sample_y), fill=color,width=2)
        draw.line((sample_x,sample_y-6,sample_x,sample_y+6), fill=color,width=2)
        caption = f"{name}: {f['packed_minus_reference_m']:+.1f} m at source crest"
        draw.text((lb[0],max(14,lb[1]-11)),caption,font=font,fill=color,anchor="ls",
                  stroke_width=2,stroke_fill="#101821")
    status = "passes" if overview["passes_diagnostic_height_gate"] else "FAILS"
    draw.text((8,raw.height+3),
              f"{overview['height_above_packed_ground_m']:.0f} m above ground | outlined DSM bodies | source-height screen {status}",
              font=font,fill="#ffffff")
    draw.text((8,raw.height+23),
              "hicancan/njupt-map | Copernicus DEM GLO-30 (EU/ESA) | © OpenStreetMap contributors (ODbL)",
              font=font,fill="#ffffff")
    annotated.save(label_path)
    receipt = {"format":"twinview-regional-overview-receipt/1",
               "renderer_revision":renderer_revision,
               "manifest_sha256":sha256(manifest),"pack_sha256":sha256(pack),
               "fixture_sha256":sha256(fixture),
               "camera_sha256":sha256(run/"overview-camera.json"),
               "audit_sha256":sha256(audit_file),
               "render_sha256":sha256(run/"overview-render.json"),
               "raw_image_sha256":sha256(image_path),"labelled_copy_sha256":sha256(label_path),
               "adapter":render["adapter"],
               "passes_diagnostic_height_gate":overview["passes_diagnostic_height_gate"]}
    write_json(run/"overview-receipt.json",receipt)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for name in ("data","fixture","run"):
        cli.add_argument(f"--{name}",required=True,type=Path)
    cli.add_argument("--renderer-revision",required=True)
    args=cli.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}",args.renderer_revision):
        cli.error("provide a full renderer commit")
    create_receipt(args.data,args.fixture,args.run,args.renderer_revision)
