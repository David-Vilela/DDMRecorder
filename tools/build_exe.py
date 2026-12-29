r"""Monta o DDMRecorder.exe e a extensão DDOCR, na pasta principal do projeto (onde você usa o app).

Uso (na pasta do projeto):  py -3.14 tools\build_exe.py

O build troca SÓ o que ele gera (lista GENERATED abaixo). Nunca mexe em macros, config.json, errors.log,
ddocr\profiles, ddocr\tessdata, lang, docs, icon, sounds nem no código (code\).

Gera:
  DDMRecorder.exe + _internal\   o programa (Python vai dentro de _internal)
  licenses\                       LICENSE.txt (a GPL-3.0) e as licenças do que vai dentro do .exe
  ddocr\tesseract\                só as DLLs que o libtesseract-5.dll usa (do Tesseract instalado no Windows),
                                  sem a informação de depuração (o libtesseract cai de ~101 MB para ~3 MB)
  ddocr\python\                   numpy (o .exe carrega daqui; ele NÃO vai dentro do .exe)
  ddocr\licenses\                 licenças do Tesseract e do numpy
  ddocr\packages.json             tamanho de cada pacote (o aviso de download mostra "~xx MB")
  Github\pacotes_github\          ddocr-base.zip, ddocr-eng.zip, ddocr-por.zip (para o GitHub Releases)
Usa (não muda): code\DDMRecorder.pyw, ddocr\tessdata (eng, por), icon\ddmr.ico, Github\LICENSE, tools\*.txt.

Precisa: Python 3.14 com numpy e PyInstaller (py -3.14 -m pip install --user pyinstaller) e o Tesseract-OCR
(UB Mannheim) instalado em C:\Program Files\Tesseract-OCR. Feche o DDMRecorder antes de rodar.
"""
import json, os, re, shutil, struct, subprocess, sys, tempfile, zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPT = os.path.join(ROOT, "code", "DDMRecorder.pyw")
OUT = ROOT                                    # o .exe fica na pasta principal
DDOCR = os.path.join(ROOT, "ddocr")
PKG = os.path.join(ROOT, "Github", "pacotes_github")
TESS = os.path.join(os.environ.get("ProgramFiles", r"C:\Program Files"), "Tesseract-OCR")
LANGS = ("eng", "por")
GENERATED = ("DDMRecorder.exe", "_internal", "licenses", os.path.join("ddocr", "packages.json"),
             os.path.join("ddocr", "tesseract"), os.path.join("ddocr", "python"), os.path.join("ddocr", "licenses"))
OLD_PLACES = ("LICENSE.txt", "ddocr_packages.json")     # onde builds antigos punham; o build novo apaga


def remove_generated(rels):
    for rel in rels:
        p = os.path.join(OUT, rel)
        if os.path.isdir(p):
            shutil.rmtree(p)
        elif os.path.exists(p):
            os.remove(p)


def pe_imports(path):
    """Nomes das DLLs que um .dll/.exe importa (tabela de imports do PE)."""
    d = open(path, "rb").read()
    pe = struct.unpack_from("<I", d, 0x3C)[0]
    nsec, opt_size = struct.unpack_from("<H", d, pe + 6)[0], struct.unpack_from("<H", d, pe + 20)[0]
    opt = pe + 24
    dd = opt + (112 if struct.unpack_from("<H", d, opt)[0] == 0x20B else 96)
    imp = struct.unpack_from("<I", d, dd + 8)[0]
    secs = []
    for i in range(nsec):
        so = opt + opt_size + i * 40
        vs, va, rs, rp = struct.unpack_from("<IIII", d, so + 8)
        secs.append((va, max(vs, rs), rp))

    def off(rva):
        for va, size, rp in secs:
            if va <= rva < va + size:
                return rva - va + rp
        raise ValueError(rva)
    out, p = [], off(imp) if imp else None
    while p is not None:
        name = struct.unpack_from("<I", d, p + 12)[0]
        if not name:
            break
        o = off(name)
        out.append(d[o:d.index(b"\0", o)].decode())
        p += 20
    return out


def tesseract_dlls():
    """O libtesseract-5.dll e as DLLs da pasta do Tesseract de que ele precisa (as do Windows ficam de fora)."""
    have = {f.lower(): f for f in os.listdir(TESS)}
    need, todo = set(), ["libtesseract-5.dll"]
    while todo:
        n = todo.pop()
        if n in need:
            continue
        need.add(n)
        todo += [i.lower() for i in pe_imports(os.path.join(TESS, have[n])) if i.lower() in have]
    return sorted(have[n] for n in need)


def strip_debug(path):
    """Tira a informação de depuração (seções .debug_* e a tabela de símbolos COFF, que ficam no fim) de uma
    DLL MinGW. A assinatura digital, se houver, sai junto (ela deixaria de valer de qualquer jeito).
    Só mexe se der para fazer com segurança. Devolve quantos bytes economizou."""
    d = bytearray(open(path, "rb").read())
    pe = struct.unpack_from("<I", d, 0x3C)[0]
    if d[pe:pe + 4] != b"PE\0\0":
        return 0
    nsec = struct.unpack_from("<H", d, pe + 6)[0]
    symptr, nsyms = struct.unpack_from("<II", d, pe + 12)
    opt_size = struct.unpack_from("<H", d, pe + 20)[0]
    opt = pe + 24
    pe32p = struct.unpack_from("<H", d, opt)[0] == 0x20B
    so = opt + opt_size
    strtab = symptr + nsyms * 18 if symptr else 0
    secs = []
    for i in range(nsec):
        o = so + i * 40
        name = bytes(d[o:o + 8]).rstrip(b"\0").decode(errors="replace")
        if name.startswith("/") and strtab:
            off = int(name[1:])
            name = bytes(d[strtab + off:d.index(b"\0", strtab + off)]).decode()
        vs, va, rs, rp = struct.unpack_from("<IIII", d, o + 8)
        secs.append((name, va, vs, rs, rp))
    keep = len(secs)
    while keep and secs[keep - 1][0].startswith(".debug"):
        keep -= 1
    if keep == len(secs) and not symptr:
        return 0
    if any(n.startswith(".debug") or len(n) > 8 for n, *_ in secs[:keep]):
        return 0
    cut_va = secs[keep][1] if keep < len(secs) else None
    ndd = struct.unpack_from("<I", d, opt + (108 if pe32p else 92))[0]
    dd = opt + (112 if pe32p else 96)
    end = max(rp + rs for _, _, _, rs, rp in secs[:keep])
    for k in range(ndd):
        rva, size = struct.unpack_from("<II", d, dd + k * 8)
        if k == 4:                                     # assinatura: fica no fim do arquivo
            if size and rva < end:
                return 0
            continue
        if size and cut_va is not None and rva >= cut_va:
            return 0
    if end > len(d):
        return 0
    last = secs[keep - 1]
    align = struct.unpack_from("<I", d, opt + 32)[0]
    new = d[:end]
    struct.pack_into("<H", new, pe + 6, keep)
    struct.pack_into("<II", new, pe + 12, 0, 0)
    struct.pack_into("<I", new, opt + 56, (last[1] + max(last[2], 1) + align - 1) // align * align)
    struct.pack_into("<I", new, opt + 64, 0)
    struct.pack_into("<II", new, dd + 4 * 8, 0, 0)
    for i in range(keep, nsec):
        new[so + i * 40:so + i * 40 + 40] = b"\0" * 40
    open(path, "wb").write(bytes(new))
    return len(d) - len(new)


def copytree_clean(src, dst):
    shutil.copytree(src, dst, ignore=shutil.ignore_patterns("tests", "__pycache__", "*.pyc", "*.pyi"))


def build_ddocr():
    import numpy
    remove_generated([os.path.join("ddocr", d) for d in ("tesseract", "python", "licenses")])
    os.makedirs(os.path.join(DDOCR, "tesseract"))
    saved = 0
    for f in tesseract_dlls():
        shutil.copy2(os.path.join(TESS, f), os.path.join(DDOCR, "tesseract", f))
        saved += strip_debug(os.path.join(DDOCR, "tesseract", f))
    print(f"depuração tirada das DLLs: {saved / 1e6:.1f} MB")
    for lang in LANGS:                             # ddocr\tessdata é do projeto: só confere
        if not os.path.isfile(os.path.join(DDOCR, "tessdata", lang + ".traineddata")):
            raise SystemExit(f"Falta ddocr\\tessdata\\{lang}.traineddata")
    site = os.path.dirname(os.path.dirname(numpy.__file__))
    copytree_clean(os.path.join(site, "numpy"), os.path.join(DDOCR, "python", "numpy"))
    if os.path.isdir(os.path.join(site, "numpy.libs")):
        shutil.copytree(os.path.join(site, "numpy.libs"), os.path.join(DDOCR, "python", "numpy.libs"))
    os.makedirs(os.path.join(DDOCR, "profiles"), exist_ok=True)
    lic = os.path.join(DDOCR, "licenses")
    os.makedirs(os.path.join(lic, "tesseract")); os.makedirs(os.path.join(lic, "numpy"))
    for f in ("LICENSE", "AUTHORS"):
        if os.path.isfile(os.path.join(TESS, "doc", f)):
            shutil.copy2(os.path.join(TESS, "doc", f), os.path.join(lic, "tesseract", f))
    for d in os.listdir(site):
        if d.startswith("numpy-") and d.endswith(".dist-info"):
            for root, _, files in os.walk(os.path.join(site, d)):
                for f in files:
                    if "LICENSE" in f.upper():
                        shutil.copy2(os.path.join(root, f), os.path.join(lic, "numpy", f))
    shutil.copy2(os.path.join(ROOT, "tools", "THIRD_PARTY_NOTICES_DDOCR.txt"),
                 os.path.join(lic, "THIRD_PARTY_NOTICES.txt"))
    print("ddocr ok:", len(os.listdir(os.path.join(DDOCR, "tesseract"))), "DLLs do Tesseract")


def zip_dir(zpath, items):
    """items: [(pasta dentro do ddocr, ...)] -> zip com os caminhos relativos ao ddocr."""
    with zipfile.ZipFile(zpath, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for rel in items:
            src = os.path.join(DDOCR, rel)
            if os.path.isfile(src):
                z.write(src, rel)
                continue
            for root, _, files in os.walk(src):
                for f in files:
                    full = os.path.join(root, f)
                    z.write(full, os.path.relpath(full, DDOCR))
    return os.path.getsize(zpath)


def build_packages():
    shutil.rmtree(PKG, ignore_errors=True)
    os.makedirs(PKG)
    sizes = {"base": zip_dir(os.path.join(PKG, "ddocr-base.zip"), ["tesseract", "python", "licenses"])}
    for lang in LANGS:
        sizes[lang] = zip_dir(os.path.join(PKG, f"ddocr-{lang}.zip"), [os.path.join("tessdata", lang + ".traineddata")])
    with open(os.path.join(DDOCR, "packages.json"), "w", encoding="utf-8") as f:
        json.dump(sizes, f, indent=1)
    remove_generated(["ddocr_packages.json"])                # lugar antigo
    for k, v in sizes.items():
        print(f"pacote {k}: {v / 1e6:.1f} MB")


SPEC = r'''
a = Analysis([{script!r}], pathex=[], hiddenimports=[], excludes=[], noarchive=False)
def _no_np(e):
    n = e[0].replace("\\", "/").lower()
    return not (n.startswith("numpy") or "/numpy" in n)
# o numpy fica FORA do .exe (vem com o DDOCR); as partes do Python que ele usa continuam dentro
a.pure = [e for e in a.pure if not e[0].startswith("numpy")]
a.binaries = [e for e in a.binaries if _no_np(e)]
a.datas = [e for e in a.datas if _no_np(e)]
pyz = PYZ(a.pure)
exe = EXE(pyz, a.scripts, [], exclude_binaries=True, name="DDMRecorder", icon={icon!r}, console=False,
          upx=False, debug=False, strip=False, version={version!r}, uac_admin=False)
coll = COLLECT(exe, a.binaries, a.datas, name="DDMRecorder", upx=False, strip=False)
'''


def version_info():
    """Informações de versão gravadas no .exe (Propriedades > Detalhes). Um .exe com nome, versão e
    descrição parece menos suspeito para os antivírus do que um sem nada."""
    src = open(SCRIPT, encoding="utf-8").read()
    ver = re.search(r'^APP_VERSION = "([^"]+)"', src, re.M).group(1)
    nums = (ver.split(".") + ["0"] * 4)[:4]
    t = "(" + ", ".join(str(int(n)) for n in nums) + ")"
    v = ".".join(nums)
    fields = {"CompanyName": "David", "FileDescription": "DDMRecorder - keyboard and mouse macro recorder",
              "FileVersion": v, "InternalName": "DDMRecorder", "LegalCopyright": "(c) 2026 David - GPL-3.0",
              "OriginalFilename": "DDMRecorder.exe", "ProductName": "DDMRecorder", "ProductVersion": v}
    strs = ", ".join(f"StringStruct({k!r}, {val!r})" for k, val in fields.items())
    return (f"VSVersionInfo(ffi=FixedFileInfo(filevers={t}, prodvers={t}, mask=0x3f, flags=0x0, OS=0x40004, "
            f"fileType=0x1, subtype=0x0, date=(0, 0)), kids=[StringFileInfo([StringTable('040904B0', [{strs}])]), "
            f"VarFileInfo([VarStruct('Translation', [1033, 1200])])])")


def build_exe():
    try:
        import PyInstaller  # noqa: F401
    except ImportError:
        print("PyInstaller não instalado: pulei o .exe. Instale com:  py -3 -m pip install --user pyinstaller")
        return False
    work = tempfile.mkdtemp(prefix="ddmr_build_")
    spec = os.path.join(work, "DDMRecorder.spec")
    version = os.path.join(work, "version.txt")
    with open(version, "w", encoding="utf-8") as f:
        f.write(version_info())
    with open(spec, "w", encoding="utf-8") as f:
        f.write(SPEC.format(script=SCRIPT, icon=os.path.join(ROOT, "icon", "ddmr.ico"), version=version))
    subprocess.check_call([sys.executable, "-m", "PyInstaller", "--noconfirm", "--clean",
                           "--distpath", os.path.join(work, "dist"), "--workpath", os.path.join(work, "build"), spec])
    dist = os.path.join(work, "dist", "DDMRecorder")
    remove_generated(("DDMRecorder.exe", "_internal", "LICENSE.txt", "licenses"))
    for name in os.listdir(dist):
        src, dst = os.path.join(dist, name), os.path.join(OUT, name)
        (shutil.copytree if os.path.isdir(src) else shutil.copy2)(src, dst)
    shutil.rmtree(work, ignore_errors=True)
    # licenças do que vai dentro do .exe (Python, Tcl/Tk, PyInstaller...)
    lic = os.path.join(OUT, "licenses")
    os.makedirs(lic, exist_ok=True)
    gpl = os.path.join(ROOT, "Github", "LICENSE")          # no repositório do GitHub ela fica em LICENSE
    shutil.copy2(gpl if os.path.isfile(gpl) else os.path.join(ROOT, "LICENSE"), os.path.join(lic, "LICENSE.txt"))
    shutil.copy2(os.path.join(ROOT, "tools", "THIRD_PARTY_NOTICES_APP.txt"), os.path.join(lic, "THIRD_PARTY_NOTICES.txt"))
    py_lic = os.path.join(sys.base_prefix, "LICENSE.txt")
    if os.path.isfile(py_lic):
        shutil.copy2(py_lic, os.path.join(lic, "Python-LICENSE.txt"))
    tk_lic = os.path.join(OUT, "_internal", "_tk_data", "license.terms")
    if os.path.isfile(tk_lic):
        shutil.copy2(tk_lic, os.path.join(lic, "TclTk-license.terms"))
    print("exe ok:", os.path.join(OUT, "DDMRecorder.exe"))
    return True


def exe_running():
    """O DDMRecorder.exe desta pasta está aberto? (aí não dá para trocar o _internal)"""
    try:
        out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq DDMRecorder.exe", "/FO", "CSV", "/NH"],
                             capture_output=True, timeout=20).stdout or b""
        return b"DDMRecorder.exe" in out
    except (OSError, subprocess.SubprocessError):
        return False


def main():
    if exe_running():
        raise SystemExit("Feche o DDMRecorder antes do build (o .exe aberto não deixa trocar os arquivos).")
    build_ddocr()
    build_packages()
    build_exe()
    remove_generated(OLD_PLACES)


if __name__ == "__main__":
    main()
