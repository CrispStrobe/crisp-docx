"""Run the Python example of the README with the installed package."""

import os
import re
import tempfile
import zipfile
from pathlib import Path

TYPES = "application/vnd.openxmlformats-officedocument.wordprocessingml"
RELS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"


def rels(*targets):
    links = "".join(
        f'<Relationship Id="rId{i}" Type="{RELS}/{kind}" Target="{target}"/>'
        for i, (kind, target) in enumerate(targets, 1)
    )
    return f'<Relationships xmlns="{PACKAGE}/relationships">{links}</Relationships>'


PARTS = {
    "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    f'<Override PartName="/word/document.xml" ContentType="{TYPES}.document.main+xml"/>'
    f'<Override PartName="/word/footnotes.xml" ContentType="{TYPES}.footnotes+xml"/></Types>',
    "_rels/.rels": rels(("officeDocument", "word/document.xml")),
    "word/_rels/document.xml.rels": rels(("footnotes", "footnotes.xml")),
    "word/document.xml": f'<w:document xmlns:w="{W}"><w:body><w:p w:rsidR="00A1"><w:r>'
    '<w:t>Siehe z. B. S. 12.</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>'
    "</w:body></w:document>",
    "word/footnotes.xml": f'<w:footnotes xmlns:w="{W}"><w:footnote w:id="1"><w:p><w:r>'
    "<w:footnoteRef/></w:r><w:r><w:t>Eine Notiz.</w:t></w:r></w:p></w:footnote></w:footnotes>",
}

readme = Path(__file__).resolve().parents[3] / "README.md"
example = re.search(r"```python\n(.*?)```", readme.read_text(encoding="utf-8"), re.S).group(1)
with tempfile.TemporaryDirectory() as folder:
    start = os.getcwd()
    os.chdir(folder)
    try:
        with zipfile.ZipFile("paper.docx", "w") as z:
            for name, xml in PARTS.items():
                z.writestr(name, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' + xml)
        names = {}
        exec(compile(example, str(readme), "exec"), names)
        assert names["ok"], names["issues"]
        assert names["counts"]["total"] > 0, names["counts"]
        parts = zipfile.ZipFile("clean.docx").namelist()
        assert "word/endnotes.xml" in parts and "word/footnotes.xml" not in parts, parts
    finally:
        os.chdir(start)
print("README example OK")
