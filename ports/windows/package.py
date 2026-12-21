"""Build the x64 desktop package after the shared dist-portable bundle is ready."""

import filecmp
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile
from xml.etree import ElementTree


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def main():
    require(len(sys.argv) == 2, "Usage: python3 ports/windows/package.py output.zip")
    root = Path(__file__).resolve().parent
    site = root.parents[1] / "dist-portable"
    out = Path(sys.argv[1]).resolve()
    require(out.suffix.lower() == ".zip", "Expected a .zip output")
    require((site / "index.html").is_file(), "Build dist-portable first")
    require((site / "assets").is_dir() and (site / "scenes").is_dir(), "Missing portable UI assets")
    out.parent.mkdir(parents=True, exist_ok=True)
    scratch = Path(os.environ.get("WINDOWS_WORK", root / "bin"))
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch) as temp:
        app = Path(temp) / "VoxPerch"
        subprocess.run(["dotnet", "restore", "--locked-mode", "-r", "win-x64"], cwd=root, check=True)
        subprocess.run(["dotnet", "publish", "-c", "Release", "--no-restore",
                        "-r", "win-x64", "-o", str(app)], cwd=root, check=True)
        for name in ("VoxPerch.exe", "VoxPerch.dll", "coreclr.dll", "System.Speech.dll",
                     "NAudio.Wasapi.dll", "NAudio.Core.dll", "WebView2Loader.dll",
                     "licenses/DotNet.txt", "licenses/DotNet-ThirdParty.txt", "licenses/Phosphor.txt",
                     "Microsoft.Web.WebView2.WinForms.dll", "Windows-README.txt", "licenses/WebView2.txt"):
            require((app / name).is_file(), f"Missing runtime file: {name}")
        version = ElementTree.parse(root / "VoxPerch.csproj").findtext("PropertyGroup/Version")
        require(version, "The project version is missing")
        for name in ("VoxPerch.exe", "VoxPerch.dll"):
            require((version + ".0").encode("utf-16le") in (app / name).read_bytes(),
                    f"Expected {name} version {version}.0")
        if (root / "WindowsTranslation.cs").exists():
            for arch in ["noavx", "avx", "avx2", "avx512"]:
                path = app / "runtimes/win-x64/native" / arch
                for native in ["ggml.dll", "ggml-base.dll", "ggml-cpu.dll", "llama.dll"]:
                    require((path / native).is_file(), f"Missing {arch}/{native}")
        for src in site.rglob("*"):
            if src.is_file():
                dest = app / "wwwroot" / src.relative_to(site)
                require(dest.is_file() and filecmp.cmp(src, dest, shallow=False), f"Outdated web asset: {src}")
        archive = Path(temp) / "publish.zip"
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as z:
            for src in sorted(app.rglob("*")):
                if src.is_file() and src.name != ".DS_Store":
                    z.write(src, src.relative_to(temp))
        with zipfile.ZipFile(archive) as z:
            require(z.testzip() is None, "ZIP integrity check failed")
            print(f"Verified Windows {version}, {len(z.namelist())} files and all web assets.")
        archive.replace(out)
        print(f"{out} ({out.stat().st_size / 1024**2:.1f} MiB)")


if __name__ == "__main__":
    main()
