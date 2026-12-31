"""核对 CLI 生成的安装包、能力和二进制摘要。"""

import hashlib
import json
from pathlib import Path
import sys
import tarfile

binary, target = sys.argv[1:]
source = json.loads(Path("plugin.json").read_text())
name = "{publisher}.{name}-{version}".format(**source)
archive = Path(f"dist/packages/{name}-{target}.tar.gz")
digest = hashlib.sha256(archive.read_bytes()).hexdigest()
assert Path(f"{archive}.sha256").read_text().strip() == f"{digest}  {archive.name}"
with tarfile.open(archive, "r:gz") as package:
    assert sorted(package.getnames()) == sorted(["plugin.json", source["main"]])
    assert all(item.isfile() for item in package)
    assert package.getmember(source["main"]).mode & 0o111
    manifest = json.load(package.extractfile("plugin.json"))
    executable = package.extractfile(source["main"]).read()
    assert executable == Path(binary).read_bytes()
    assert b"/home/" not in executable and b"/Users/" not in executable

for field in (
    "manifestVersion",
    "publisher",
    "name",
    "version",
    "main",
    "runtime",
    "engines",
    "configurationSchema",
    "secretFields",
):
    assert manifest[field] == source[field], field
assert manifest["package"]["protocolVersion"] == 7
assert manifest["package"]["target"] == {"os": "linux", "architecture": "x86_64"}
assert manifest["package"]["files"] == {source["main"]: hashlib.sha256(executable).hexdigest()}
assert list(manifest["contributes"]) == ["middleware"]
middleware = manifest["contributes"]["middleware"]
assert middleware["version"] == 6 and middleware["stages"] == ["http"]
assert sorted(middleware["httpPaths"]) == ["/v1/account-groups/fast-mode", "/v1/accounts/weekly-quota"]
print(f"Verified {archive}  {digest}")
