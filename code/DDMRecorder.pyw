# -*- coding: utf-8 -*-
# DDMRecorder - keyboard and mouse macro recorder for Windows
# Copyright (C) 2026 David
#
# This program is free software: you can redistribute it and/or modify it under the terms of the GNU General
# Public License as published by the Free Software Foundation, either version 3 of the License, or (at your
# option) any later version.
#
# This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the
# implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License
# for more details. You should have received a copy of the GNU General Public License along with this program
# (LICENSE). If not, see <https://www.gnu.org/licenses/>.
"""
DDMRecorder (David's Macro Recorder) — gravador de macros para Windows.

Grava movimentos e cliques do mouse, rolagem e teclas, e reproduz tudo com
os mesmos tempos e posições. Cada passo tem a sua própria espera (ms), editável.

Sem dependências externas: Python 3 + tkinter + API do Windows via ctypes
(ganchos de baixo nível SetWindowsHookEx para gravar, SendInput/SetCursorPos
para reproduzir).

Executar:  C:\\Windows\\pyw.exe -3 -I DDMRecorder.pyw
"""

import copy
import ctypes
import base64
import hashlib
import html.parser
import json
import math
import os
import queue
import re
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import unicodedata
import urllib.request
import zipfile
import zlib
from ctypes import wintypes
from datetime import datetime

import tkinter as tk
import tkinter.font as tkfont
from tkinter import filedialog, messagebox, ttk

try:
    import winsound
except ImportError:  # pragma: no cover
    winsound = None

APP_NAME = "DDMRecorder"
APP_ID = "David.DDMRecorder"       # identidade na barra de tarefas (ícone próprio, não o do Python)
COPYRIGHT = "© 2026 David — Software livre (licença GPL-3.0), sem garantia."
APP_VERSION = "1.1"
FILE_FORMAT = "gravador-macros/1"

# ---------------------------------------------------------------------------
# Pastas e arquivos (ao lado do .exe; rodando o código de code\, na pasta de cima, a mesma do .exe)
# ---------------------------------------------------------------------------
if getattr(sys, "frozen", False):
    BASE_DIR = os.path.dirname(sys.executable)
else:
    BASE_DIR = os.path.dirname(os.path.abspath(__file__))
    if os.path.basename(BASE_DIR).lower() == "code":
        BASE_DIR = os.path.dirname(BASE_DIR)

DATA_ROOT = MACROS_DIR = TRASH_DIR = CONFIG_PATH = LOG_PATH = PROFILES_DIR = ""
ICON_PATH = os.path.join(BASE_DIR, "icon", "ddmr.ico")


def set_data_dir(path):
    global DATA_ROOT, MACROS_DIR, TRASH_DIR, CONFIG_PATH, LOG_PATH, PROFILES_DIR
    DATA_ROOT = path
    MACROS_DIR = os.path.join(path, "macros")
    PROFILES_DIR = os.path.join(path, "ddocr", "profiles")   # perfis do DDOCR (o que o usuário ensinou, por jogo)
    TRASH_DIR = os.path.join(MACROS_DIR, "trash")
    CONFIG_PATH = os.path.join(path, "data", "config.json")
    LOG_PATH = os.path.join(path, "txt", "errors.log")


def migrate_old_names(path):
    """Versões antigas usavam nomes em português: macros\\lixeira, erros.log, ocr\\, ocr_perfis\\ e
    ddocr\\perfis. Renomeia para os nomes novos (sem apagar nada; se o novo já existe, deixa o antigo)."""
    j = os.path.join
    moves = [(j(path, "macros", "lixeira"), j(path, "macros", "trash")),
             (j(path, "erros.log"), j(path, "txt", "errors.log")),
             (j(path, "errors.log"), j(path, "txt", "errors.log")),
             (j(path, "config.json"), j(path, "data", "config.json")),
             (j(path, "ocr_perfis"), j(path, "ddocr", "profiles")),
             (j(path, "ddocr", "perfis"), j(path, "ddocr", "profiles")),
             (j(path, "ddocr", "licencas"), j(path, "ddocr", "licenses"))]
    if path == BASE_DIR:
        moves += [(j(BASE_DIR, "ocr", "tessdata"), j(BASE_DIR, "ddocr", "tessdata")),
                  (j(BASE_DIR, "ddocr_packages.json"), j(BASE_DIR, "ddocr", "packages.json")),
                  (j(BASE_DIR, "LICENSE.txt"), j(BASE_DIR, "licenses", "LICENSE.txt"))]
    for old, new in moves:
        try:
            if os.path.exists(old) and not os.path.exists(new):
                os.makedirs(os.path.dirname(new), exist_ok=True)
                os.rename(old, new)
        except OSError:
            pass
    try:
        old = j(path, "ddocr", "profiles", "lixeira")
        if os.path.isdir(old) and not os.path.exists(j(path, "ddocr", "profiles", "trash")):
            os.rename(old, j(path, "ddocr", "profiles", "trash"))
        if path == BASE_DIR and os.path.isdir(j(BASE_DIR, "ocr")) and not os.listdir(j(BASE_DIR, "ocr")):
            os.rmdir(j(BASE_DIR, "ocr"))                  # só se ficou vazia
    except OSError:
        pass


set_data_dir(BASE_DIR)


def log_exception(context=""):
    try:
        os.makedirs(os.path.dirname(LOG_PATH), exist_ok=True)
        with open(LOG_PATH, "a", encoding="utf-8") as f:
            f.write(f"\n[{datetime.now():%Y-%m-%d %H:%M:%S}] {context}\n")
            f.write(traceback.format_exc())
    except Exception:
        pass


# ---------------------------------------------------------------------------
# Idioma: os textos do código estão em português; tr() troca pelo do arquivo lang/<idioma>.json
# (chave = texto em português; "{nome}" = valor que entra no texto). Inglês é o padrão.
# ---------------------------------------------------------------------------
LANGS = ("en", "pt")
LANG_NAMES = {"en": "English (EN-US)", "pt": "Português (PT-BR)"}
LANG = "pt"
_TR = {}
_LABEL_ORIG = {}


def tr(text, **kw):
    t = _TR.get(text, text)
    if not kw:
        return t
    try:
        return t.format(**kw)
    except (KeyError, IndexError, ValueError):   # tradução com erro: usa o português
        return text.format(**kw)


def set_language(lang):
    """Troca o idioma dos textos (vale para as janelas criadas depois; a principal pede reiniciar)."""
    global LANG, _TR, APP_NAME, HOTKEY_ACTIONS
    LANG = lang if lang in LANGS else "en"
    table = {}
    if LANG != "pt":
        try:
            with open(os.path.join(BASE_DIR, "lang", LANG + ".json"), encoding="utf-8") as f:
                table = {k: v for k, v in json.load(f).items() if isinstance(k, str) and isinstance(v, str)}
        except Exception:
            log_exception("idioma " + LANG)
    _TR = table
    # rótulos definidos no nível do módulo (tipos de passo, botões, teclas...): refaz no idioma novo
    for name in ("BUTTON_PT", "KEY_NAMES", "COND_OP_LABELS", "COND_OP_SHORT", "MOUSE_MODE_LABELS",
                 "TYPE_LABELS", "BLOCK_NAMES"):
        d = globals()[name]
        orig = _LABEL_ORIG.setdefault(name, dict(d))
        d.clear()
        d.update({k: tr(v) for k, v in orig.items()})
    BUTTON_FROM_PT.clear()
    BUTTON_FROM_PT.update({v: k for k, v in BUTTON_PT.items()})
    hk = _LABEL_ORIG.setdefault("HOTKEY_ACTIONS", HOTKEY_ACTIONS)
    HOTKEY_ACTIONS = tuple((a, tr(label)) for a, label in hk)
    APP_NAME = tr(_LABEL_ORIG.setdefault("APP_NAME", APP_NAME))


# ---------------------------------------------------------------------------
# API do Windows
# ---------------------------------------------------------------------------
user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
winmm = ctypes.WinDLL("winmm")

LRESULT = ctypes.c_ssize_t
ULONG_PTR = ctypes.c_size_t
HOOKPROC = ctypes.WINFUNCTYPE(LRESULT, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM)


class KBDLLHOOKSTRUCT(ctypes.Structure):
    _fields_ = [("vkCode", wintypes.DWORD), ("scanCode", wintypes.DWORD),
                ("flags", wintypes.DWORD), ("time", wintypes.DWORD),
                ("dwExtraInfo", ULONG_PTR)]


class MSLLHOOKSTRUCT(ctypes.Structure):
    _fields_ = [("pt", wintypes.POINT), ("mouseData", wintypes.DWORD),
                ("flags", wintypes.DWORD), ("time", wintypes.DWORD),
                ("dwExtraInfo", ULONG_PTR)]


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [("dx", wintypes.LONG), ("dy", wintypes.LONG),
                ("mouseData", wintypes.DWORD), ("dwFlags", wintypes.DWORD),
                ("time", wintypes.DWORD), ("dwExtraInfo", ULONG_PTR)]


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [("wVk", wintypes.WORD), ("wScan", wintypes.WORD),
                ("dwFlags", wintypes.DWORD), ("time", wintypes.DWORD),
                ("dwExtraInfo", ULONG_PTR)]


class HARDWAREINPUT(ctypes.Structure):
    _fields_ = [("uMsg", wintypes.DWORD), ("wParamL", wintypes.WORD),
                ("wParamH", wintypes.WORD)]


class _INPUTUNION(ctypes.Union):
    _fields_ = [("mi", MOUSEINPUT), ("ki", KEYBDINPUT), ("hi", HARDWAREINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wintypes.DWORD), ("u", _INPUTUNION)]


# --- Raw Input (deslocamento "cru" do mouse, que os jogos 3D usam para a câmera)
WNDPROC = ctypes.WINFUNCTYPE(LRESULT, wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM)


class WNDCLASSW(ctypes.Structure):
    _fields_ = [("style", wintypes.UINT), ("lpfnWndProc", WNDPROC),
                ("cbClsExtra", ctypes.c_int), ("cbWndExtra", ctypes.c_int),
                ("hInstance", wintypes.HINSTANCE), ("hIcon", wintypes.HICON),
                ("hCursor", wintypes.HANDLE), ("hbrBackground", wintypes.HBRUSH),
                ("lpszMenuName", wintypes.LPCWSTR), ("lpszClassName", wintypes.LPCWSTR)]


class RAWINPUTDEVICE(ctypes.Structure):
    _fields_ = [("usUsagePage", wintypes.USHORT), ("usUsage", wintypes.USHORT),
                ("dwFlags", wintypes.DWORD), ("hwndTarget", wintypes.HWND)]


class RAWINPUTHEADER(ctypes.Structure):
    _fields_ = [("dwType", wintypes.DWORD), ("dwSize", wintypes.DWORD),
                ("hDevice", wintypes.HANDLE), ("wParam", wintypes.WPARAM)]


class RAWMOUSE(ctypes.Structure):
    _fields_ = [("usFlags", wintypes.USHORT), ("ulButtons", wintypes.ULONG),
                ("ulRawButtons", wintypes.ULONG), ("lLastX", wintypes.LONG),
                ("lLastY", wintypes.LONG), ("ulExtraInformation", wintypes.ULONG)]


class RAWINPUT_MOUSE(ctypes.Structure):
    _fields_ = [("header", RAWINPUTHEADER), ("mouse", RAWMOUSE)]


class CURSORINFO(ctypes.Structure):
    _fields_ = [("cbSize", wintypes.DWORD), ("flags", wintypes.DWORD),
                ("hCursor", wintypes.HANDLE), ("ptScreenPos", wintypes.POINT)]


user32.RegisterClassW.argtypes = [ctypes.POINTER(WNDCLASSW)]
user32.RegisterClassW.restype = wintypes.ATOM
user32.CreateWindowExW.argtypes = [wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
                                   ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                                   wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID]
user32.CreateWindowExW.restype = wintypes.HWND
user32.DestroyWindow.argtypes = [wintypes.HWND]
user32.DefWindowProcW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.DefWindowProcW.restype = LRESULT
user32.DispatchMessageW.argtypes = [ctypes.POINTER(wintypes.MSG)]
user32.DispatchMessageW.restype = LRESULT
user32.RegisterRawInputDevices.argtypes = [ctypes.POINTER(RAWINPUTDEVICE), wintypes.UINT, wintypes.UINT]
user32.RegisterRawInputDevices.restype = wintypes.BOOL
user32.GetRawInputData.argtypes = [wintypes.HANDLE, wintypes.UINT, wintypes.LPVOID,
                                   ctypes.POINTER(wintypes.UINT), wintypes.UINT]
user32.GetRawInputData.restype = wintypes.UINT
user32.GetCursorInfo.argtypes = [ctypes.POINTER(CURSORINFO)]
user32.GetCursorInfo.restype = wintypes.BOOL

WM_INPUT = 0x00FF
RID_INPUT = 0x10000003
RIM_TYPEMOUSE = 0
RIDEV_INPUTSINK = 0x100
MOUSE_MOVE_ABSOLUTE = 0x01
HWND_MESSAGE = wintypes.HWND(-3)
CURSOR_SHOWING = 0x01


user32.GetForegroundWindow.restype = wintypes.HWND
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD


def app_window_in_front():
    """True quando a janela ativa é deste programa."""
    hwnd = user32.GetForegroundWindow()
    if not hwnd:
        return False
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return pid.value == os.getpid()


def cursor_hidden():
    """True quando o cursor está escondido (ex.: jogo com a câmera seguindo o mouse)."""
    ci = CURSORINFO()
    ci.cbSize = ctypes.sizeof(CURSORINFO)
    if not user32.GetCursorInfo(ctypes.byref(ci)):
        return False
    return not (ci.flags & CURSOR_SHOWING) or not ci.hCursor


user32.SetWindowsHookExW.argtypes = [ctypes.c_int, HOOKPROC, wintypes.HINSTANCE, wintypes.DWORD]
user32.SetWindowsHookExW.restype = ctypes.c_void_p
user32.CallNextHookEx.argtypes = [ctypes.c_void_p, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM]
user32.CallNextHookEx.restype = LRESULT
user32.UnhookWindowsHookEx.argtypes = [ctypes.c_void_p]
user32.UnhookWindowsHookEx.restype = wintypes.BOOL
user32.GetMessageW.argtypes = [ctypes.POINTER(wintypes.MSG), wintypes.HWND, wintypes.UINT, wintypes.UINT]
user32.GetMessageW.restype = ctypes.c_int
user32.PostThreadMessageW.argtypes = [wintypes.DWORD, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.PostThreadMessageW.restype = wintypes.BOOL
user32.SendInput.argtypes = [wintypes.UINT, ctypes.POINTER(INPUT), ctypes.c_int]
user32.SendInput.restype = wintypes.UINT
user32.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
user32.SetCursorPos.restype = wintypes.BOOL
user32.GetCursorPos.argtypes = [ctypes.POINTER(wintypes.POINT)]
user32.GetCursorPos.restype = wintypes.BOOL
user32.GetAsyncKeyState.argtypes = [ctypes.c_int]
user32.GetAsyncKeyState.restype = ctypes.c_short
user32.GetKeyNameTextW.argtypes = [wintypes.LONG, wintypes.LPWSTR, ctypes.c_int]
user32.GetKeyNameTextW.restype = ctypes.c_int
user32.MapVirtualKeyW.argtypes = [wintypes.UINT, wintypes.UINT]
user32.MapVirtualKeyW.restype = wintypes.UINT
user32.GetSystemMetrics.argtypes = [ctypes.c_int]
user32.GetSystemMetrics.restype = ctypes.c_int
kernel32.GetModuleHandleW.argtypes = [wintypes.LPCWSTR]
kernel32.GetModuleHandleW.restype = ctypes.c_void_p
kernel32.GetCurrentThreadId.restype = wintypes.DWORD
kernel32.CreateMutexW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR]
kernel32.CreateMutexW.restype = ctypes.c_void_p
kernel32.CloseHandle.argtypes = [ctypes.c_void_p]
kernel32.CloseHandle.restype = wintypes.BOOL

WH_KEYBOARD_LL = 13
WH_MOUSE_LL = 14
WM_QUIT = 0x0012
WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP = 0x100, 0x101, 0x104, 0x105
WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOUSEHWHEEL = 0x200, 0x20A, 0x20E
LLKHF_EXTENDED, LLKHF_INJECTED = 0x01, 0x10
LLMHF_INJECTED = 0x01

VK_ESCAPE = 0x1B
VK_F1, VK_F12 = 0x70, 0x7B
CTRL_VKS = {0x11, 0xA2, 0xA3}
MOD_VKS = {"ctrl": CTRL_VKS, "shift": {0x10, 0xA0, 0xA1}, "alt": {0x12, 0xA4, 0xA5}, "win": {0x5B, 0x5C}}
ALL_MOD_VKS = set().union(*MOD_VKS.values())
MOD_NAMES = (("ctrl", "Ctrl"), ("shift", "Shift"), ("alt", "Alt"), ("win", "Win"))

# Atalhos configuráveis (Opções > Atalhos). Padrão: Ctrl+R, Ctrl+E e Ctrl+J.
HOTKEY_ACTIONS = (("record", "Gravar"), ("save", "Salvar gravação"), ("discard", "Descartar gravação"),
                  ("stop", "Interromper reprodução"), ("timer", "Cronômetro simples"),
                  ("timer_prog", "Cronômetro programado"))
DEFAULT_HOTKEYS = {"record": {"vk": 0x52, "ctrl": True}, "save": {"vk": 0x45, "ctrl": True},
                   "discard": {"vk": 0x4A, "ctrl": True},
                   "stop": {"vk": 0x4B, "ctrl": True},    # Ctrl+K: deixa o Esc livre para as macros
                   "timer": {"vk": 0x54, "ctrl": True, "alt": True},        # Ctrl+Alt+T
                   "timer_prog": {"vk": 0x59, "ctrl": True, "alt": True}}   # Ctrl+Alt+Y (no ABNT2, AltGr+T/Y não fazem caractere)
# Com o Num Lock desligado, as teclas do teclado numérico chegam como estas (sem o flag "estendida")
NUMPAD_NAV_VK = {0x60: 0x2D, 0x61: 0x23, 0x62: 0x28, 0x63: 0x22, 0x64: 0x25,
                 0x65: 0x0C, 0x66: 0x27, 0x67: 0x24, 0x68: 0x26, 0x69: 0x21}
TK_KP_VK = {"KP_0": 0x60, "KP_Insert": 0x60, "KP_1": 0x61, "KP_End": 0x61, "KP_2": 0x62, "KP_Down": 0x62,
            "KP_3": 0x63, "KP_Next": 0x63, "KP_4": 0x64, "KP_Left": 0x64, "KP_5": 0x65, "KP_Begin": 0x65,
            "KP_6": 0x66, "KP_Right": 0x66, "KP_7": 0x67, "KP_Home": 0x67, "KP_8": 0x68, "KP_Up": 0x68,
            "KP_9": 0x69, "KP_Prior": 0x69}


def normalize_hotkey(hk):
    """{"vk": int, "ctrl": bool, "shift": bool, "alt": bool, "win": bool} ou ValueError."""
    if not isinstance(hk, dict):
        raise ValueError(tr("atalho inválido"))
    vk = hk.get("vk")
    if isinstance(vk, bool) or not isinstance(vk, int) or not 1 <= vk <= 254:
        raise ValueError(tr("tecla inválida"))
    if vk in ALL_MOD_VKS:
        raise ValueError(tr("Ctrl, Shift, Alt e Win sozinhos não podem ser atalho"))
    out = {"vk": vk}
    for m, _ in MOD_NAMES:
        out[m] = bool(hk.get(m, False))
    return out


def hotkey_name(hk):
    parts = [label for m, label in MOD_NAMES if hk.get(m)]
    return "+".join(parts + [key_name(hk["vk"])])


def hotkey_matches(hk, vk, extended, mods, extra_mods_ok=False):
    """mods = (ctrl, shift, alt, win). Teclado numérico vale com Num Lock ligado ou desligado.
    extra_mods_ok: aceita modificadores a mais (usado no Interromper: a macro pode estar segurando Shift etc.)."""
    need = tuple(bool(hk.get(m)) for m, _ in MOD_NAMES)
    if extra_mods_ok:
        if any(n and not h for n, h in zip(need, mods)):
            return False
    elif need != tuple(mods):
        return False
    if vk == hk["vk"]:
        return True
    return NUMPAD_NAV_VK.get(hk["vk"]) == vk and not extended


def validate_hotkeys(keys):
    """Confere os atalhos juntos. Retorna dict normalizado ou ValueError com a explicação.
    Atalho que falta (ex.: config.json de versão antiga, sem "stop") recebe o padrão."""
    out = {}
    for action, label in HOTKEY_ACTIONS:
        try:
            hk = normalize_hotkey(keys.get(action, DEFAULT_HOTKEYS[action]))
        except ValueError as e:
            raise ValueError(f"{label}: {e}")
        plain = not any(hk[m] for m, _ in MOD_NAMES)
        if hk["vk"] == VK_ESCAPE and plain and action != "stop":
            raise ValueError(tr("{label}: Esc sozinho só pode ser usado em \"Interromper reprodução\".", label=label))
        if VK_F1 <= hk["vk"] <= VK_F12 and plain:
            raise ValueError(tr("{label}: F1–F12 sozinhas são das macros. Use com Ctrl, Shift ou Alt.", label=label))
        out[action] = hk
    seen = {}
    for action, label in HOTKEY_ACTIONS:
        k = tuple(sorted(out[action].items()))
        if k in seen:
            raise ValueError(tr("\"{label}\" e \"{v1}\" estão com o mesmo atalho.", label=label, v1=seen[k]))
        seen[k] = label
    return out

BUTTONS = ("left", "right", "middle", "x1", "x2")
BUTTON_PT = {"left": "esquerdo", "right": "direito", "middle": "do meio",
             "x1": "lateral 1", "x2": "lateral 2"}
BUTTON_FROM_PT = {v: k for k, v in BUTTON_PT.items()}
# (flag apertar, flag soltar) do SendInput
MOUSE_FLAGS = {"left": (0x0002, 0x0004), "right": (0x0008, 0x0010),
               "middle": (0x0020, 0x0040), "x1": (0x0080, 0x0100), "x2": (0x0080, 0x0100)}
BUTTON_MSGS = {0x201: ("left", True), 0x202: ("left", False),
               0x204: ("right", True), 0x205: ("right", False),
               0x207: ("middle", True), 0x208: ("middle", False),
               0x20B: ("x", True), 0x20C: ("x", False)}

# Teclas "estendidas" (precisam do flag KEYEVENTF_EXTENDEDKEY)
EXT_VKS = {0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2C, 0x2D, 0x2E,
           0x5B, 0x5C, 0x5D, 0x6F, 0x90, 0xA3, 0xA5,
           0xAD, 0xAE, 0xAF, 0xB0, 0xB1, 0xB2, 0xB3}

KEY_NAMES = {
    0x08: "Backspace", 0x09: "Tab", 0x0D: "Enter", 0x10: "Shift", 0x11: "Ctrl",
    0x12: "Alt", 0x13: "Pause", 0x14: "Caps Lock", 0x1B: "Esc", 0x20: "Espaço",
    0x21: "Page Up", 0x22: "Page Down", 0x23: "End", 0x24: "Home",
    0x25: "Seta ←", 0x26: "Seta ↑", 0x27: "Seta →", 0x28: "Seta ↓",
    0x2C: "Print Screen", 0x2D: "Insert", 0x2E: "Delete",
    0x5B: "Windows", 0x5C: "Windows dir.", 0x5D: "Menu",
    0x6A: "Num *", 0x6B: "Num +", 0x6D: "Num -", 0x6E: "Num ,", 0x6F: "Num /",
    0x90: "Num Lock", 0x91: "Scroll Lock",
    0xA0: "Shift esq.", 0xA1: "Shift dir.", 0xA2: "Ctrl esq.", 0xA3: "Ctrl dir.",
    0xA4: "Alt esq.", 0xA5: "Alt dir. (AltGr)",
    0xAD: "Mudo", 0xAE: "Volume -", 0xAF: "Volume +",
    0xB0: "Próxima faixa", 0xB1: "Faixa anterior", 0xB2: "Parar mídia", 0xB3: "Play/Pause",
}
for _n in range(10):
    KEY_NAMES[0x60 + _n] = f"Num {_n}"
for _n in range(24):
    KEY_NAMES[0x70 + _n] = f"F{_n + 1}"

TK_KEYSYM_VK = {"Control_L": 0xA2, "Control_R": 0xA3, "Shift_L": 0xA0, "Shift_R": 0xA1,
                "Alt_L": 0xA4, "Alt_R": 0xA5, "Win_L": 0x5B, "Win_R": 0x5C}


def key_name(vk, scan=0, ext=False):
    if vk == 0x0D and ext:
        return tr("Enter (numérico)")
    if vk in KEY_NAMES:
        return KEY_NAMES[vk]
    if 0x30 <= vk <= 0x39 or 0x41 <= vk <= 0x5A:
        return chr(vk)
    if not scan:
        scan = user32.MapVirtualKeyW(vk, 0)
    buf = ctypes.create_unicode_buffer(64)
    lp = ((scan & 0xFF) << 16) | (1 << 24 if ext else 0)
    if scan and user32.GetKeyNameTextW(lp, buf, 64) > 0:
        return buf.value
    return f"VK 0x{vk:02X}"


def key_choice_list():
    """(nome, vk) para a lista de teclas do editor."""
    items = [(KEY_NAMES[v], v) for v in sorted(KEY_NAMES)]
    items += [(chr(v), v) for v in range(0x41, 0x5B)]
    items += [(chr(v), v) for v in range(0x30, 0x3A)]
    return items


def get_cursor_pos():
    pt = wintypes.POINT()
    if user32.GetCursorPos(ctypes.byref(pt)):
        return pt.x, pt.y
    return 0, 0


gdi32 = ctypes.WinDLL("gdi32", use_last_error=True)
gdi32.GetPixel.argtypes = [wintypes.HDC, ctypes.c_int, ctypes.c_int]
gdi32.GetPixel.restype = wintypes.DWORD
user32.GetDC.argtypes = [wintypes.HWND]
user32.GetDC.restype = wintypes.HDC
user32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
user32.ReleaseDC.restype = ctypes.c_int
CLR_INVALID = 0xFFFFFFFF


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [("biSize", wintypes.DWORD), ("biWidth", wintypes.LONG), ("biHeight", wintypes.LONG),
                ("biPlanes", wintypes.WORD), ("biBitCount", wintypes.WORD), ("biCompression", wintypes.DWORD),
                ("biSizeImage", wintypes.DWORD), ("biXPelsPerMeter", wintypes.LONG),
                ("biYPelsPerMeter", wintypes.LONG), ("biClrUsed", wintypes.DWORD), ("biClrImportant", wintypes.DWORD)]


gdi32.CreateCompatibleDC.argtypes = [wintypes.HDC]
gdi32.CreateCompatibleDC.restype = wintypes.HDC
gdi32.CreateCompatibleBitmap.argtypes = [wintypes.HDC, ctypes.c_int, ctypes.c_int]
gdi32.CreateCompatibleBitmap.restype = wintypes.HBITMAP
gdi32.SelectObject.argtypes = [wintypes.HDC, wintypes.HGDIOBJ]
gdi32.SelectObject.restype = wintypes.HGDIOBJ
gdi32.BitBlt.argtypes = [wintypes.HDC, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                         wintypes.HDC, ctypes.c_int, ctypes.c_int, wintypes.DWORD]
gdi32.BitBlt.restype = wintypes.BOOL
gdi32.GetDIBits.argtypes = [wintypes.HDC, wintypes.HBITMAP, wintypes.UINT, wintypes.UINT, ctypes.c_void_p,
                            ctypes.c_void_p, wintypes.UINT]
gdi32.GetDIBits.restype = ctypes.c_int
gdi32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
gdi32.DeleteDC.argtypes = [wintypes.HDC]
SRCCOPY = 0x00CC0020
MAX_GRAB_PIXELS = 4_000_000   # área máxima copiada de uma vez (~16 MB)


def _grab_box(hdc, x0, y0, w, h):
    """Copia um retângulo da tela de uma vez só (BGRA, de cima para baixo). None se falhar."""
    mdc = gdi32.CreateCompatibleDC(hdc)
    bmp = gdi32.CreateCompatibleBitmap(hdc, w, h)
    try:
        if not mdc or not bmp:
            return None
        old = gdi32.SelectObject(mdc, bmp)
        ok = gdi32.BitBlt(mdc, 0, 0, w, h, hdc, x0, y0, SRCCOPY)
        gdi32.SelectObject(mdc, old)
        if not ok:
            return None
        bi = BITMAPINFOHEADER(ctypes.sizeof(BITMAPINFOHEADER), w, -h, 1, 32, 0, 0, 0, 0, 0, 0)
        buf = ctypes.create_string_buffer(w * h * 4)
        if gdi32.GetDIBits(mdc, bmp, 0, h, buf, ctypes.byref(bi), 0) != h:
            return None
        return buf.raw
    finally:
        if bmp:
            gdi32.DeleteObject(bmp)
        if mdc:
            gdi32.DeleteDC(mdc)


def screen_colors(points):
    """Cores (r, g, b) da tela nos pontos [(x, y)...]; None onde não deu para ler.
    Lê a tela UMA vez (o retângulo que contém todos os pontos): ler pixel por pixel custa
    ~17 ms cada e, com um jogo rodando, bem mais — isso travava a janela "Comparar imagem"."""
    if not points:
        return []
    vx, vy = user32.GetSystemMetrics(76), user32.GetSystemMetrics(77)
    vw, vh = user32.GetSystemMetrics(78), user32.GetSystemMetrics(79)
    inside = [(int(x), int(y)) for x, y in points]
    ok_pts = [(x, y) for x, y in inside if vx <= x < vx + vw and vy <= y < vy + vh]
    out = {}
    hdc = user32.GetDC(None)
    if not hdc:
        return [None] * len(points)
    try:
        if ok_pts:
            x0, y0 = min(p[0] for p in ok_pts), min(p[1] for p in ok_pts)
            x1, y1 = max(p[0] for p in ok_pts), max(p[1] for p in ok_pts)
            w, h = x1 - x0 + 1, y1 - y0 + 1
            raw = _grab_box(hdc, x0, y0, w, h) if w * h <= MAX_GRAB_PIXELS else None
            for x, y in ok_pts:
                if raw is not None:
                    o = ((y - y0) * w + (x - x0)) * 4
                    out[(x, y)] = (raw[o + 2], raw[o + 1], raw[o])
                else:   # pontos muito espalhados: um pixel por vez
                    c = gdi32.GetPixel(hdc, x, y)
                    out[(x, y)] = None if c == CLR_INVALID else (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF)
        return [out.get(p) for p in inside]
    finally:
        user32.ReleaseDC(None, hdc)


MAX_SHOT_PIXELS = 40_000_000   # print da tela inteira: até ~160 MB (vários monitores 4K)


def screen_capture():
    """Print da tela inteira (todos os monitores): (x0, y0, largura, altura, BGRA) ou None."""
    vx, vy = user32.GetSystemMetrics(76), user32.GetSystemMetrics(77)
    vw, vh = user32.GetSystemMetrics(78), user32.GetSystemMetrics(79)
    if vw <= 0 or vh <= 0 or vw * vh > MAX_SHOT_PIXELS:
        return None
    hdc = user32.GetDC(None)
    if not hdc:
        return None
    try:
        raw = _grab_box(hdc, vx, vy, vw, vh)
    finally:
        user32.ReleaseDC(None, hdc)
    return None if raw is None else (vx, vy, vw, vh, raw)


def rgb_hex(rgb):
    return "#%02X%02X%02X" % tuple(rgb)


def hex_rgb(s):
    s = str(s).strip().lstrip("#")
    if not re.fullmatch(r"[0-9a-fA-F]{6}", s):
        raise ValueError(tr("cor inválida: {s!r} (use #RRGGBB)", s=s))
    return int(s[0:2], 16), int(s[2:4], 16), int(s[4:6], 16)


def screen_info():
    gm = user32.GetSystemMetrics
    info = {"x": gm(76), "y": gm(77), "w": gm(78), "h": gm(79)}
    try:
        info["dpi"] = int(user32.GetDpiForSystem())
    except Exception:
        pass
    return info


def set_dpi_awareness():
    """Coordenadas em pixels físicos, iguais na gravação e na reprodução."""
    try:
        if user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4)):
            return "per-monitor v2"
    except Exception:
        pass
    try:
        if ctypes.windll.shcore.SetProcessDpiAwareness(2) == 0:
            return "per-monitor"
    except Exception:
        pass
    try:
        user32.SetProcessDPIAware()
        return "sistema"
    except Exception:
        return "nenhum"


class WinOutput:
    """Envia entradas reais ao Windows (separado para poder testar o Player)."""

    @staticmethod
    def _send(inp):
        return user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))

    def set_cursor(self, x, y):
        user32.SetCursorPos(int(x), int(y))

    def move_rel(self, dx, dy):
        """Movimento relativo: chega ao jogo como se o mouse tivesse se mexido."""
        inp = INPUT(type=0)
        inp.u.mi = MOUSEINPUT(int(dx), int(dy), 0, 0x0001, 0, 0)  # MOUSEEVENTF_MOVE
        return self._send(inp)

    def button(self, button, up):
        down_f, up_f = MOUSE_FLAGS[button]
        data = 1 if button == "x1" else 2 if button == "x2" else 0
        inp = INPUT(type=0)
        inp.u.mi = MOUSEINPUT(0, 0, data, up_f if up else down_f, 0, 0)
        return self._send(inp)

    def wheel(self, delta, horizontal):
        inp = INPUT(type=0)
        inp.u.mi = MOUSEINPUT(0, 0, int(delta) & 0xFFFFFFFF, 0x01000 if horizontal else 0x0800, 0, 0)
        return self._send(inp)

    def key(self, vk, scan, ext, up):
        if not scan:
            scan = user32.MapVirtualKeyW(vk, 0)
        flags = (0x0001 if ext else 0) | (0x0002 if up else 0)
        inp = INPUT(type=1)
        inp.u.ki = KEYBDINPUT(vk, scan & 0xFFFF, flags, 0, 0)
        return self._send(inp)


# ---------------------------------------------------------------------------
# DDOCR: texto na tela com o Tesseract 5 (motor aberto, Apache-2.0), chamado direto pela DLL (sem abrir um
# processo por leitura). Idioma = o do app: inglês -> eng, português -> por (bases tessdata_fast em
# ocr\tessdata). A imagem é preparada para jogos: cinza, inverte texto claro em fundo escuro, estica o
# contraste, aumenta letra pequena e põe borda branca.
# ---------------------------------------------------------------------------
# O DDOCR é uma extensão separada na pasta ddocr (ao lado do DDMRecorder.exe), baixada só por quem quer ler a
# tela: ddocr\tesseract (DLLs), ddocr\tessdata (idiomas), ddocr\python (numpy) e ddocr\profiles. Rodando o
# .pyw, sem ddocr\tesseract e ddocr\python usa o Tesseract instalado no Windows e o numpy do Python.
OCR_DIR = os.path.join(BASE_DIR, "ddocr")
TESSDATA_DIR = os.path.join(OCR_DIR, "tessdata")
DDOCR_PY_DIR = os.path.join(OCR_DIR, "python")
OCR_LANGS = {"en": "eng", "pt": "por"}
DDOCR_LANGS = (("eng", "Inglês"), ("por", "Português"))     # ordem na janela de download
DDOCR_URL = "https://github.com/David-Vilela/DDMRecorder/releases/download/ddocr-v1"   # pasta dos pacotes (GitHub Releases)
# SHA-256 dos pacotes publicados em DDOCR_URL. Trocou um zip no GitHub? Troque o valor aqui (e no Rust: ddocr.rs).
DDOCR_SHA256 = {
    "base": "46803a0ab30b402848f9d439bbdd85756d4fa1c5b11958e1a04621c06ddd2bff",
    "eng": "c70b9b52c050330f6d306facd3c6279f37426702fbebcfe9ba9778ddbd796bae",
    "por": "8e66f1a29fc507380fc4062539798183315a6928dfc3087ab3779febf9f27bbc",
}
DDOCR_SIZES = {"base": 19_700_000, "eng": 2_000_000, "por": 1_000_000}   # se faltar ddocr\packages.json


def ddocr_paths():
    """No .exe, o numpy vem com o DDOCR (ddocr\\python): entra no caminho de import quando existe."""
    if os.path.isdir(DDOCR_PY_DIR) and DDOCR_PY_DIR not in sys.path:
        sys.path.insert(0, DDOCR_PY_DIR)
    import importlib
    importlib.invalidate_caches()


ddocr_paths()


def ddocr_status():
    """O que do DDOCR está no PC: (base, idiomas). base = Tesseract + numpy; idiomas = {"eng", "por"}."""
    import importlib.util
    try:
        has_np = importlib.util.find_spec("numpy") is not None
    except (ImportError, ValueError):
        has_np = False
    base = has_np and find_tesseract_dll() is not None
    langs = {c for c, _ in DDOCR_LANGS if os.path.isfile(os.path.join(TESSDATA_DIR, c + ".traineddata"))}
    return base, langs


def ddocr_sizes():
    """Tamanho de cada pacote (bytes): do ddocr\\packages.json que o build grava."""
    out = dict(DDOCR_SIZES)
    try:
        p = os.path.join(BASE_DIR, "ddocr", "packages.json")
        if not os.path.isfile(p):
            p = os.path.join(BASE_DIR, "ddocr_packages.json")            # lugar antigo
        with open(p, encoding="utf-8") as f:
            d = json.load(f)
        for k in out:
            if isinstance(d.get(k), int) and d[k] > 0:
                out[k] = d[k]
    except (OSError, ValueError, AttributeError):
        pass
    return out


def fmt_mb(n):
    return f"{max(1, round(n / 1e6))} MB"


def extract_zip_safe(path, dest):
    """Extrai o zip em dest sem deixar nenhum arquivo sair dessa pasta."""
    root = os.path.realpath(dest)
    with zipfile.ZipFile(path) as z:
        for m in z.infolist():
            target = os.path.realpath(os.path.join(root, m.filename))
            if target != root and not target.startswith(root + os.sep):
                raise ValueError(tr("arquivo suspeito no pacote: {n}", n=m.filename))
        z.extractall(root)
TESS_PSM_BLOCK, TESS_PSM_LINE = 6, 7


def grab_region(r):
    """Pixels BGRA de uma região da tela: (w, h, bytes) ou None."""
    w, h = int(r.get("w", 0)), int(r.get("h", 0))
    if w <= 0 or h <= 0 or w * h > MAX_GRAB_PIXELS:
        return None
    hdc = user32.GetDC(None)
    if not hdc:
        return None
    try:
        raw = _grab_box(hdc, int(r["x"]), int(r["y"]), w, h)
    finally:
        user32.ReleaseDC(None, hdc)
    return None if raw is None else (w, h, raw)


def find_tesseract_dll():
    """libtesseract-5.dll: primeiro a cópia que viaja com o app (ddocr\\tesseract), depois a instalação do Windows."""
    dirs = [os.path.join(OCR_DIR, "tesseract"),
            os.path.join(os.environ.get("ProgramFiles", r"C:\Program Files"), "Tesseract-OCR"),
            os.path.join(os.environ.get("LOCALAPPDATA", ""), "Programs", "Tesseract-OCR")]
    for d in dirs:
        p = os.path.join(d, "libtesseract-5.dll")
        if os.path.isfile(p):
            return p
    return None


class DDOcr:
    """OCR do DDRecorder (Tesseract). read_region() devolve o texto (linhas separadas por \\n) ou None, e
    .error diz o motivo."""

    def __init__(self):
        self.lib = None
        self.api = None
        self.api_lang = None
        self.np = None
        self.lock = threading.Lock()
        self.error = ""

    @property
    def language(self):
        return OCR_LANGS.get(LANG, "eng")

    def _load(self):
        lang = self.language
        if self.api is not None and self.api_lang == lang:
            return True
        try:
            import numpy as np
        except ImportError as e:
            self.error = (tr("o DDOCR não está instalado (Opções > Gravação > Baixar o DDOCR)")
                          if getattr(sys, "frozen", False) else tr("falta a biblioteca numpy para o DDOCR: {e}", e=e))
            return False
        if not os.path.isfile(os.path.join(TESSDATA_DIR, lang + ".traineddata")):
            self.error = tr("falta a base do idioma {lang} em ddocr\\tessdata", lang=lang)
            return False
        if self.lib is None:
            dll = find_tesseract_dll()
            if not dll:
                self.error = (tr("o DDOCR não está instalado (Opções > Gravação > Baixar o DDOCR)")
                              if getattr(sys, "frozen", False)
                              else tr("o Tesseract não está instalado (instale o Tesseract-OCR da UB Mannheim)"))
                return False
            try:
                os.add_dll_directory(os.path.dirname(dll))
                lib = ctypes.CDLL(dll)
            except OSError as e:
                self.error = tr("não consegui carregar o Tesseract: {e}", e=e)
                return False
            v = ctypes.c_void_p
            lib.TessBaseAPICreate.restype = v
            lib.TessBaseAPIInit3.argtypes = [v, ctypes.c_char_p, ctypes.c_char_p]
            lib.TessBaseAPIInit3.restype = ctypes.c_int
            lib.TessBaseAPISetPageSegMode.argtypes = [v, ctypes.c_int]
            lib.TessBaseAPISetVariable.argtypes = [v, ctypes.c_char_p, ctypes.c_char_p]
            lib.TessBaseAPISetVariable.restype = ctypes.c_int
            lib.TessBaseAPISetImage.argtypes = [v, ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                                                ctypes.c_int]
            lib.TessBaseAPISetSourceResolution.argtypes = [v, ctypes.c_int]
            lib.TessBaseAPIGetUTF8Text.argtypes = [v]
            lib.TessBaseAPIGetUTF8Text.restype = v
            lib.TessDeleteText.argtypes = [v]
            for fn in ("TessBaseAPIClear", "TessBaseAPIEnd", "TessBaseAPIDelete"):
                getattr(lib, fn).argtypes = [v]
            self.lib = lib
        self._end()
        api = self.lib.TessBaseAPICreate()
        if self.lib.TessBaseAPIInit3(api, TESSDATA_DIR.encode("utf-8"), lang.encode("ascii")) != 0:
            self.lib.TessBaseAPIDelete(api)
            self.error = tr("o Tesseract não abriu a base {lang}", lang=lang)
            return False
        self.lib.TessBaseAPISetVariable(api, b"debug_file", b"NUL")
        self.api, self.api_lang, self.np = api, lang, np
        self.error = ""
        return True

    def warm_up(self):
        threading.Thread(target=lambda: self._locked(self._load), name="ddocr", daemon=True).start()

    def _locked(self, fn, *a):
        with self.lock:
            return fn(*a)

    def prepare(self, w, h, raw, prep=None):
        """Pixels BGRA da tela -> imagem cinza (8 bits) pronta para o Tesseract: (bytes, largura, altura).
        prep (do perfil): "color" = só os pixels dessa cor viram texto (tol = quanto pode variar), "bin" =
        preto e branco puro, "k" = aumento (0 = automático)."""
        np = self.np
        prep = prep or {}
        if prep.get("color"):
            m = color_mask(rgb_array(w, h, raw), prep["color"], prep.get("tol", 40))
            g = np.where(m, 0.0, 255.0).astype(np.float32)                 # texto preto, resto branco
        else:
            g = gray_text_dark(w, h, raw)
            if prep.get("bin"):
                g = np.where(g > otsu_level(g), 255.0, 0.0).astype(np.float32)
        k = 4 if h < 24 else 3 if h < 40 else 2 if h < 100 else 1           # letra pequena: aumenta
        if prep.get("k"):
            k = int(prep["k"])
        k = max(1, min(k, int((6_000_000 / max(1, w * h)) ** 0.5)))
        if k > 1:
            ys = np.linspace(0, h - 1, h * k)
            xs = np.linspace(0, w - 1, w * k)
            y0, x0 = np.floor(ys).astype(int), np.floor(xs).astype(int)
            y1, x1 = np.minimum(y0 + 1, h - 1), np.minimum(x0 + 1, w - 1)
            wy, wx = (ys - y0)[:, None], (xs - x0)[None, :]
            g = (g[y0][:, x0] * (1 - wx) + g[y0][:, x1] * wx) * (1 - wy) + \
                (g[y1][:, x0] * (1 - wx) + g[y1][:, x1] * wx) * wy
        g = np.pad(g, 12, constant_values=255)                              # borda branca
        out = np.ascontiguousarray(g.astype(np.uint8))
        return out, out.shape[1], out.shape[0]

    def read_bgra(self, w, h, raw, prep=None, digits=False):
        """Texto lido pelo Tesseract (sem perfil = preparo automático). digits = só números e / . , : % -."""
        with self.lock:
            if not self._load():
                return None
            try:
                img, W, H = self.prepare(w, h, raw, prep)
                lib, api = self.lib, self.api
                psm = (prep or {}).get("psm") or (TESS_PSM_LINE if h < 34 else TESS_PSM_BLOCK)
                lib.TessBaseAPISetPageSegMode(api, int(psm))
                lib.TessBaseAPISetVariable(api, b"tessedit_char_whitelist", DIGIT_CHARS.encode() if digits else b"")
                lib.TessBaseAPISetImage(api, img.ctypes.data, W, H, 1, W)
                lib.TessBaseAPISetSourceResolution(api, 300)
                p = lib.TessBaseAPIGetUTF8Text(api)
                txt = ctypes.string_at(p).decode("utf-8", "replace") if p else ""
                if p:
                    lib.TessDeleteText(p)
                lib.TessBaseAPIClear(api)
                self.error = ""
                return "\n".join(l.strip() for l in txt.splitlines() if l.strip())
            except Exception as e:
                self.error = tr("erro no DDOCR: {e}", e=e)
                log_exception("DDOCR")
                return None

    def read(self, w, h, raw, profile=None, digits=False):
        """Leitura completa: fonte do jogo (se o perfil aprendeu uma), senão o Tesseract com o preparo do
        perfil; depois corrige pelas palavras do jogo. profile = nome do perfil, o próprio dict ou None."""
        prof = profile if isinstance(profile, dict) else load_profile(profile)
        txt = None
        if prof and (prof.get("font") or {}).get("glyphs"):
            try:
                txt = font_read(w, h, raw, prof)
            except Exception:
                log_exception("fonte do jogo")
                txt = None
        if txt is None:
            if prof and prof.get("junk"):
                try:
                    raw = erase_junk(w, h, raw, prof)
                except Exception:
                    log_exception("apagar o que não é texto")
            txt = self.read_bgra(w, h, raw, (prof or {}).get("prep"), digits)
            if txt is None:
                return None
        txt = apply_drop(txt, (prof or {}).get("drop"))
        if digits:
            return " ".join("".join(c for c in txt if c in DIGIT_CHARS or c.isspace()).split())
        return correct_words(txt, (prof or {}).get("words"))

    def read_region(self, r, profile=None, digits=False):
        """Texto da região da tela (x, y, w, h). None = não deu para ler."""
        g = grab_region(r)
        if g is None:
            self.error = tr("não consegui ler essa região da tela")
            return None
        return self.read(*g, profile=profile, digits=digits)

    def _end(self):
        if self.api is not None and self.lib is not None:
            try:
                self.lib.TessBaseAPIEnd(self.api)
                self.lib.TessBaseAPIDelete(self.api)
            except OSError:
                pass
        self.api = self.api_lang = None

    def close(self):
        with self.lock:
            self._end()


OCR = DDOcr()


# ---------------------------------------------------------------------------
# DDOCR personalizável: perfis por jogo (o que o usuário ensinou), leitura "parecida", palavras do jogo,
# fonte do jogo (gabaritos de cada letra, aprendidos com print + texto certo), ícones (corações) e barra (%).
# Tudo com numpy; os perfis ficam em ddocr\profiles\<nome>.json com as amostras em ddocr\profiles\<nome>\*.png.
# ---------------------------------------------------------------------------
DIGIT_CHARS = "0123456789/.,:%-"
DEFAULT_PROFILE = ""                 # "" = Padrão (o preparo automático de sempre)
FUZZY_LEVELS = (0.0, 0.85, 0.75, 0.65)
FUZZY_LABELS = ("Não (texto exato)", "Pouco (quase igual)", "Médio", "Muito (bem diferente)")
_CONFUSE = str.maketrans({"0": "o", "1": "l", "i": "l", "|": "l", "!": "l", "5": "s", "$": "s", "8": "b"})
GLYPH_W, GLYPH_H = 12, 16
FONT_MIN_SCORE = 0.78
MAX_SAMPLES = 30


def rgb_array(w, h, raw):
    """BGRA -> matriz (h, w, 3) RGB em int16."""
    import numpy as np
    return np.frombuffer(raw, dtype=np.uint8).reshape(h, w, 4)[:, :, 2::-1].astype(np.int16)


def color_mask(rgb, color, tol):
    """Pixels com a cor (cada canal pode variar até tol)."""
    import numpy as np
    c = np.array(hex_rgb(color), dtype=np.int16)
    return np.abs(rgb - c).max(axis=2) <= int(tol)


def gray_text_dark(w, h, raw):
    """Cinza com o texto escuro e o fundo claro (inverte quando o fundo é escuro) e contraste esticado."""
    import numpy as np
    img = np.frombuffer(raw, dtype=np.uint8).reshape(h, w, 4)[:, :, :3].astype(np.float32)
    g = img @ np.array([0.114, 0.587, 0.299], dtype=np.float32)              # BGR -> cinza
    border = np.concatenate([g[0], g[-1], g[:, 0], g[:, -1]])
    if np.median(border) < 128:                                             # fundo escuro: inverte
        g = 255.0 - g
    lo, hi = np.percentile(g, 2), np.percentile(g, 98)
    if hi - lo > 8:                                                         # estica o contraste
        g = np.clip((g - lo) * (255.0 / (hi - lo)), 0, 255)
    return g


def otsu_level(g):
    """Limiar de Otsu (separa texto e fundo pelo histograma)."""
    import numpy as np
    hist = np.bincount(np.clip(g, 0, 255).astype(np.uint8).ravel(), minlength=256).astype(np.float64)
    p = hist / max(1.0, hist.sum())
    omega, mu = np.cumsum(p), np.cumsum(p * np.arange(256))
    sb = (mu[-1] * omega - mu) ** 2 / (omega * (1 - omega) + 1e-12)
    return int(np.argmax(sb))


def text_mask(w, h, raw, prep=None):
    """Pixels de texto (True), do mesmo jeito que o preparo do perfil vê a imagem."""
    prep = prep or {}
    if prep.get("color"):
        return color_mask(rgb_array(w, h, raw), prep["color"], prep.get("tol", 40))
    g = gray_text_dark(w, h, raw)
    return g <= otsu_level(g)   # <=: com só dois tons (texto nítido) o limiar é o próprio tom do texto


# ---------------------------------------------------------------- comparar textos
def levenshtein(a, b):
    if a == b:
        return 0
    if len(a) < len(b):
        a, b = b, a
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb)))
        prev = cur
    return prev[-1]


def text_similarity(a, b):
    """0 a 1: quanto os textos se parecem (sem maiúsculas, acentos e espaços)."""
    a, b = fold_text(a), fold_text(b)
    if not a and not b:
        return 1.0
    return 1.0 - levenshtein(a, b) / max(len(a), len(b))


def text_found(got, want, fuzzy=0):
    """O texto procurado aparece no que foi lido? fuzzy 1-3 aceita parecido (WA5TED = WASTED)."""
    g, w = fold_text(got)[:400], fold_text(want)
    if not w:
        return False
    if w in g:
        return True
    if not fuzzy:
        return False
    g2, w2 = g.translate(_CONFUSE), w.translate(_CONFUSE)
    if w2 in g2:
        return True
    thr = FUZZY_LEVELS[max(0, min(int(fuzzy), 3))]
    n, best = len(w2), 0.0
    for L in {max(1, n - 1), n, n + 1}:
        for i in range(max(1, len(g2) - L + 1)):
            seg = g2[i:i + L]
            best = max(best, 1.0 - levenshtein(seg, w2) / max(len(seg), n))
            if best >= thr:
                return True
    return False


_ROMAN_RE = re.compile(r"^M{0,3}(CM|CD|D?C{0,3})(XC|XL|L?X{0,3})(IX|IV|V?I{0,3})$")
_ROMAN_VAL = {"I": 1, "V": 5, "X": 10, "L": 50, "C": 100, "D": 500, "M": 1000}
_ROMAN_OCR = str.maketrans({"l": "I", "|": "I", "!": "I"})     # o OCR costuma ler o I romano assim


def roman_value(tok):
    """'IV' -> 4; None se não for número romano. Só maiúsculas (e l | ! que o OCR troca pelo I)."""
    t = (tok or "").strip(".,:;)(").translate(_ROMAN_OCR)
    if not t or not _ROMAN_RE.match(t):
        return None
    total = 0
    for i, ch in enumerate(t):
        v = _ROMAN_VAL[ch]
        total += -v if i + 1 < len(t) and _ROMAN_VAL[t[i + 1]] > v else v
    return total


def romans_to_numbers(text):
    """Troca cada palavra que é número romano pelo número: "Protocol II" -> "Protocol 2"."""
    out = []
    for tok in (text or "").split(" "):
        v = roman_value(tok)
        out.append(str(v) if v else tok)
    return " ".join(out)


def find_fuzzy(text, key):
    """Onde está key dentro de text: (início, fim) no texto original, ou None. Ignora maiúsculas, acentos,
    espaços e pontuação; aceita leitura parecida (Protoco1 = Protocol)."""
    core, pos = [], []
    for i, ch in enumerate(text or ""):
        f = fold_text(ch)
        if f and f.isalnum():
            core.append(f.translate(_CONFUSE))
            pos.append(i)
    want = "".join(ch.translate(_CONFUSE) for ch in fold_text(key) if ch.isalnum())
    if not want and (key or "").strip():          # só pontuação (ex.: "/"): procura do jeito que está
        k = (text or "").find(key.strip())
        return None if k < 0 else (k, k + len(key.strip()))
    if not want or not core:
        return None
    g = "".join(core)
    k = g.find(want)
    if k < 0:
        if len(want) < 4:
            return None
        best, k, n = 0.75, -1, len(want)
        for L in (n, n - 1, n + 1):
            for i in range(0, max(1, len(g) - L + 1)):
                seg = g[i:i + L]
                sc = 1.0 - levenshtein(seg, want) / max(len(seg), n)
                if sc > best:
                    best, k, kl = sc, i, L
        if k < 0:
            return None
        return pos[k], pos[min(k + kl, len(pos)) - 1] + 1
    return pos[k], pos[k + len(want) - 1] + 1


PICK_OPEN, PICK_CLOSE = ";(;", ";);"


def pick_span(text, pattern=""):
    """Onde está a parte que o Pegar só guarda: (início, fim) em text, ou None se não achou o guia.
    pattern vazio = tudo. Com *: o * é o que fica. "Gold: *" = o que vem depois de Gold: (até o fim da linha);
    "Reward: * gold" = entre os dois; "* gold" = o que vem antes de gold (desde o começo da linha).
    Sem *: a linha inteira que tem esse texto."""
    text = text or ""
    pattern = (pattern or "").strip()
    if not pattern or pattern == "*":
        return 0, len(text)
    pre, star, suf = pattern.partition("*")
    pre, suf = pre.strip(), suf.strip()

    def line_bounds(a, b):
        ls = text.rfind("\n", 0, a) + 1
        le = text.find("\n", b)
        return ls, (len(text) if le < 0 else le)
    if not star:
        hit = find_fuzzy(text, pre)
        return None if hit is None else line_bounds(*hit)
    if pre:
        hit = find_fuzzy(text, pre)
        if hit is None:
            return None
        start = hit[1]
        _, end = line_bounds(start, start)
        if suf:
            h2 = find_fuzzy(text[start:end], suf)
            if h2 is not None:
                end = start + h2[0]
        while start < end and text[start] in " \t:=":
            start += 1
        while end > start and text[end - 1].isspace():
            end -= 1
        return start, end
    hit = find_fuzzy(text, suf)
    if hit is None:
        return None
    start, end = line_bounds(*hit)[0], hit[0]
    while end > start and text[end - 1].isspace():
        end -= 1
    return start, end


def pick_text(text, pattern="", roman=False):
    """Só a parte do texto lido que vai para a variável (veja pick_span). roman: I, II, IV... viram 1, 2, 4.
    Devolve None quando não acha o guia."""
    text = (text or "").replace("\r", "")
    span = pick_span(text, pattern)
    if span is None:
        return None
    out = " ".join(text[span[0]:span[1]].split())
    return romans_to_numbers(out) if roman else out


def pick_summary(pattern):
    """A regra do Pegar só em palavras."""
    p = (pattern or "").strip()
    if not p or p == "*":
        return tr("o texto todo")
    pre, star, suf = p.partition("*")
    pre, suf = pre.strip(), suf.strip()
    if not star:
        return tr("a linha que tem \"{a}\"", a=pre)
    if pre and suf:
        return tr("o que está entre \"{a}\" e \"{b}\"", a=pre, b=suf)
    if pre:
        return tr("o que vem depois de \"{a}\" (até o fim da linha)", a=pre)
    return tr("o que vem antes de \"{b}\" (desde o começo da linha)", b=suf)


def _guide_words(tokens, extra=0):
    """Palavras-guia (a mais perto primeiro): até achar uma palavra de verdade (3+ letras), no máximo 3."""
    n = 0
    for i, tok in enumerate(tokens[:3]):
        n = i + 1
        if sum(ch.isalpha() for ch in tok) >= 3:
            break
    return tokens[:min(len(tokens), n + extra)]


def _split_lines(x):
    return re.split(re.escape(LINE_MARK) + r"|\n", x)


def pick_from_marked(marked, read=None):
    """Variável desejada marcada ("Reward: ;(;350;); gold") -> regra do Pegar só ("Reward: * gold").
    As palavras ao lado da marca viram o guia; com read (o texto lido), aumenta o guia até a regra pegar
    exatamente o que foi marcado. Devolve (regra, erro); regra "" = o texto todo."""
    s = str(marked or "")
    if s.count(PICK_OPEN) != 1 or s.count(PICK_CLOSE) != 1 or s.index(PICK_OPEN) > s.index(PICK_CLOSE):
        return None, tr("Use um {a} antes e um {b} depois da parte que vai para a variável.", a=PICK_OPEN, b=PICK_CLOSE)
    a, b = s.index(PICK_OPEN), s.index(PICK_CLOSE)
    before, inner_raw, after = s[:a], s[a + len(PICK_OPEN):b], s[b + len(PICK_CLOSE):]
    inner = from_marked(inner_raw)
    if not inner:
        return None, tr("A parte marcada está vazia.")
    outside = from_marked(before) or from_marked(after)
    if "\n" in inner:
        if not outside:
            return "", None
        return None, tr("Marque uma parte de uma linha só (ou o texto todo).")
    pre_toks = [t for t in _split_lines(before)[-1].split() if "*" not in t]
    suf_toks = [t for t in _split_lines(after)[0].split() if "*" not in t]
    if not outside:
        return "", None
    cands = []
    for extra in range(3):
        if not pre_toks and not suf_toks:            # a linha inteira foi marcada: guia = começo da linha
            cand = " ".join(_guide_words(inner.split(), extra))
        else:
            pre = " ".join(reversed(_guide_words(list(reversed(pre_toks)), extra)))
            suf = " ".join(_guide_words(suf_toks, extra))
            cand = f"{pre} * {suf}".strip()
        if cand not in cands:
            cands.append(cand)
    if read is not None:
        want = " ".join(inner.split())
        for cand in cands:
            if pick_text(read, cand) == want:
                return cand, None
    return cands[0], None


def marked_from_pick(read, pattern=""):
    """O texto lido com ;(; e ;); em volta do que a regra pega (tudo, se a regra não acha nada)."""
    t = (read or "").replace("\r", "").strip()
    span = pick_span(t, pattern) if pattern else None
    a, z = span if span else (0, len(t))
    x = t[:a] + "\x01" + t[a:z] + "\x02" + t[z:]
    return to_marked(x).replace("\x01", PICK_OPEN).replace("\x02", PICK_CLOSE)


def correct_words(text, words):
    """Troca cada palavra lida pela palavra do jogo mais parecida (se for bem parecida)."""
    if not text or not words:
        return text
    vocab = []
    for w in words:
        f = fold_text(w).translate(_CONFUSE)
        if len(f) >= 3:
            vocab.append((f, w))
    if not vocab:
        return text

    def fix(m):
        tok = m.group(0)
        f = fold_text(tok).translate(_CONFUSE)
        if len(f) < 3:
            return tok
        best, word = 0.0, tok
        for v, w in vocab:
            sim = 1.0 - levenshtein(f, v) / max(len(f), len(v))
            if sim > best:
                best, word = sim, w
        return word if best >= 0.7 else tok
    return re.sub(r"\S+", fix, text)


# ---------------------------------------------------------------- fonte do jogo (gabaritos)
def _runs(v, gap=1):
    """Trechos [início, fim) onde v é verdadeiro; buracos de até gap-1 posições não cortam."""
    import numpy as np
    idx = np.flatnonzero(v)
    if not len(idx):
        return []
    cut = np.flatnonzero(np.diff(idx) > gap)
    starts = np.r_[idx[0], idx[cut + 1]]
    ends = np.r_[idx[cut], idx[-1]] + 1
    return list(zip(starts.tolist(), ends.tolist()))


def segment_glyphs(mask):
    """Linhas de texto e as letras de cada uma: [{"h": altura, "glyphs": [(x0, x1, y0, y1, bitmap)]}]."""
    import numpy as np
    rows = _runs(mask.any(axis=1))
    if not rows:
        return []
    tall = max(b - a for a, b in rows)
    merged = []
    for a, b in rows:                                  # pedaços baixos (pingo do i, acento) juntam na linha vizinha
        if merged and (b - a < 0.4 * tall or merged[-1][1] - merged[-1][0] < 0.4 * tall) and a - merged[-1][1] <= max(2, tall // 3):
            merged[-1] = (merged[-1][0], b)
        else:
            merged.append((a, b))
    lines = []
    for y0, y1 in merged:
        line = mask[y0:y1]
        H = y1 - y0
        glyphs = []
        for x0, x1 in _runs(line.any(axis=0)):
            sub = line[:, x0:x1]
            ys = np.flatnonzero(sub.any(axis=1))
            g = sub[ys[0]:ys[-1] + 1]
            if g.sum() >= 2:
                glyphs.append((x0, x1, int(ys[0]), int(ys[-1]) + 1, g))
        if glyphs:
            lines.append({"h": H, "glyphs": glyphs})
    return lines


def glyph_features(g, line_h, top):
    import numpy as np
    h, w = g.shape
    ys = ((np.arange(GLYPH_H) + 0.5) * h / GLYPH_H).astype(int)
    xs = ((np.arange(GLYPH_W) + 0.5) * w / GLYPH_W).astype(int)
    grid = g[ys][:, xs]
    return {"grid": "".join("1" if v else "0" for v in grid.ravel()), "aspect": round(w / h, 3),
            "relh": round(h / max(1, line_h), 3), "top": round(top / max(1, line_h), 3)}


def _grid_array(s):
    import numpy as np
    return np.frombuffer(s.encode("ascii"), dtype=np.uint8) == ord("1")


def glyph_score(a, t, a_grid=None):
    import numpy as np
    ga = _grid_array(a["grid"]) if a_grid is None else a_grid
    diff = float(np.mean(ga != _grid_array(t["grid"])))
    shape = abs(math.log(max(1e-3, a["aspect"]) / max(1e-3, t["aspect"])))
    return 1.0 - diff - 0.5 * shape - 0.5 * abs(a["relh"] - t["relh"]) - 0.3 * abs(a["top"] - t["top"])


def _is_junk(f, junk, a_grid=None):
    """O desenho bate com algo que o usuário disse que não é texto?"""
    return any(glyph_score(f, j, a_grid) >= FONT_MIN_SCORE for j in junk or ())


def _drop_junk_lines(lines, junk):
    if not junk:
        return lines
    out = []
    for line in lines:
        keep = [g for g in line["glyphs"] if not _is_junk(glyph_features(g[4], line["h"], g[2]), junk)]
        if keep:
            out.append({"h": line["h"], "glyphs": keep})
    return out


def learn_junk(samples, prep):
    """O que o usuário APAGOU do texto lido vira "não é texto": o desenho (quando as letras lidas batem
    com os pedaços da imagem) e a palavra inteira apagada. Devolve (gabaritos de lixo, palavras descartadas)."""
    import difflib
    junk, drop = [], set()
    for smp in samples:
        if len(smp) < 5 or not smp[4]:
            continue
        w, h, raw, label, read = smp[:5]
        rt, lt = read.split(), label.split()
        for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, [fold_text(t) for t in rt],
                                                          [fold_text(t) for t in lt], autojunk=False).get_opcodes():
            if op == "delete":
                drop.update(fold_text(t) for t in rt[i1:i2] if fold_text(t))
        a = "".join(c for c in read if not c.isspace())
        b = "".join(c for c in label if not c.isspace())
        deleted = set()
        for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
            if op == "delete":
                deleted.update(range(i1, i2))
        if not deleted:
            continue
        glyphs = [(g, line["h"]) for line in segment_glyphs(text_mask(w, h, raw, prep)) for g in line["glyphs"]]
        if len(glyphs) != len(a):
            continue
        for i in sorted(deleted):
            g, lh = glyphs[i]
            f = dict(glyph_features(g[4], lh, g[2]), ch="")
            if not _is_junk(f, junk):
                junk.append(f)
    return junk[:40], sorted(drop)[:200]


def apply_drop(text, drop):
    """Tira do texto as palavras que o usuário disse que não são texto."""
    if not text or not drop:
        return text
    dset = set(drop)
    lines = []
    for line in text.split("\n"):
        kept = [t for t in line.split() if fold_text(t) not in dset]
        if kept:
            lines.append(" ".join(kept))
    return "\n".join(lines)


def erase_junk(w, h, raw, prof):
    """Pinta com a cor do fundo os desenhos que não são texto (antes do Tesseract ler)."""
    import numpy as np
    junk = prof.get("junk") or []
    if not junk:
        return raw
    mask = text_mask(w, h, raw, prof.get("prep"))
    img = np.frombuffer(raw, dtype=np.uint8).reshape(h, w, 4).copy()
    border = np.concatenate([img[0], img[-1], img[:, 0], img[:, -1]])
    bg = np.median(border, axis=0).astype(np.uint8)
    hit = False
    for y0, y1 in _runs(mask.any(axis=1)):
        sub = mask[y0:y1]
        for x0, x1 in _runs(sub.any(axis=0)):
            g = sub[:, x0:x1]
            ys = np.flatnonzero(g.any(axis=1))
            gg = g[ys[0]:ys[-1] + 1]
            if gg.sum() >= 2 and _is_junk(glyph_features(gg, y1 - y0, int(ys[0])), junk):
                img[max(0, y0 - 1):min(h, y1 + 1), max(0, x0 - 1):min(w, x1 + 1)] = bg
                hit = True
    return img.tobytes() if hit else raw


def learn_font(samples, prep, junk=None):
    """Aprende o desenho de cada letra nas amostras em que o número de letras bate com o texto certo."""
    per = {}
    for smp in samples:
        w, h, raw, label = smp[:4]
        lines = _drop_junk_lines(segment_glyphs(text_mask(w, h, raw, prep)), junk)
        labs = [l for l in str(label).split("\n") if l.strip()]
        if len(lines) != len(labs):
            continue
        for line, lab in zip(lines, labs):
            chars = [c for c in lab if not c.isspace()]
            if len(chars) != len(line["glyphs"]):
                continue
            for (x0, x1, y0, y1, g), c in zip(line["glyphs"], chars):
                lst = per.setdefault(c, [])
                if len(lst) < 3:
                    lst.append(dict(glyph_features(g, line["h"], y0), ch=c))
    return {"glyphs": [g for lst in per.values() for g in lst]} if per else None


def font_read(w, h, raw, prof):
    """Lê com os gabaritos da fonte do jogo. None se alguma letra não bater bem (aí o Tesseract lê)."""
    import numpy as np
    font = prof.get("font") or {}
    temps = (font.get("glyphs") or [])
    if not temps:
        return None
    temps = temps + [dict(j, ch="") for j in prof.get("junk") or []]
    lines = segment_glyphs(text_mask(w, h, raw, prof.get("prep")))
    if not lines:
        return None
    out = []
    for line in lines:
        gl = line["glyphs"]
        widths = [g[1] - g[0] for g in gl]
        gaps = [gl[i + 1][0] - gl[i][1] for i in range(len(gl) - 1)]
        med_gap = float(np.median(gaps)) if gaps else 0.0
        med_w = float(np.median(widths)) if widths else 1.0
        space = max(2.0 * med_gap + 1, 0.45 * med_w, 2)
        txt = []
        for i, (x0, x1, y0, y1, g) in enumerate(gl):
            f = glyph_features(g, line["h"], y0)
            ga = _grid_array(f["grid"])
            best, ch = -1.0, None
            for t in temps:
                sc = glyph_score(f, t, ga)
                if sc > best:
                    best, ch = sc, t["ch"]
            if best < FONT_MIN_SCORE:
                return None
            if not ch:                                    # desenho do jogo, não é letra
                continue
            if txt and i and gaps[i - 1] >= space:
                txt.append(" ")
            txt.append(ch)
        if txt:
            out.append("".join(txt))
    return "\n".join(out)


# ---------------------------------------------------------------- perfis
def profile_slug(name):
    s = re.sub(r"[^\w\- ]", "", unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode()).strip()
    return re.sub(r"\s+", "_", s)[:40] or "perfil"


def profile_path(name):
    return os.path.join(PROFILES_DIR, profile_slug(name) + ".json")


def new_profile(name):
    return {"name": " ".join(str(name).split())[:40], "color": None, "prep": {}, "font": None, "words": [],
            "samples": [], "report": None, "junk": [], "drop": []}


_PROFILE_CACHE = {}


def load_profile(name):
    """Perfil pelo nome (None = Padrão ou não existe). Guardado em memória enquanto o arquivo não muda."""
    if not name:
        return None
    p = profile_path(name)
    try:
        mt = os.path.getmtime(p)
    except OSError:
        return None
    hit = _PROFILE_CACHE.get(p)
    if hit and hit[0] == mt:
        return hit[1]
    try:
        with open(p, encoding="utf-8") as f:
            d = json.load(f)
    except (OSError, ValueError):
        log_exception("perfil " + name)
        return None
    prof = new_profile(d.get("name") or name)
    for k in ("color", "prep", "font", "words", "samples", "report", "junk", "drop"):
        if k in d:
            prof[k] = d[k]
    _PROFILE_CACHE[p] = (mt, prof)
    return prof


def save_profile(prof):
    os.makedirs(PROFILES_DIR, exist_ok=True)
    p = profile_path(prof["name"])
    tmp = p + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(prof, f, ensure_ascii=False, indent=1)
    os.replace(tmp, p)
    _PROFILE_CACHE.pop(p, None)


def list_profiles():
    """Nomes dos perfis salvos (em ordem alfabética)."""
    names = []
    try:
        files = sorted(os.listdir(PROFILES_DIR))
    except OSError:
        return names
    for fn in files:
        if fn.endswith(".json"):
            prof = load_profile_file(os.path.join(PROFILES_DIR, fn))
            if prof:
                names.append(prof["name"])
    return sorted(names, key=str.casefold)


def load_profile_file(path):
    try:
        with open(path, encoding="utf-8") as f:
            d = json.load(f)
        return d if isinstance(d, dict) and d.get("name") else None
    except (OSError, ValueError):
        return None


def sample_dir(prof):
    return os.path.join(PROFILES_DIR, profile_slug(prof["name"]))


def png_write(path, w, h, raw_bgra):
    """Grava BGRA como PNG RGB (só o necessário, sem bibliotecas)."""
    rgb = bytearray(w * h * 3)
    rgb[0::3], rgb[1::3], rgb[2::3] = raw_bgra[2::4], raw_bgra[1::4], raw_bgra[0::4]
    rows = b"".join(b"\x00" + bytes(rgb[y * w * 3:(y + 1) * w * 3]) for y in range(h))

    def chunk(k, d):
        return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d) & 0xffffffff)
    data = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))
    with open(path, "wb") as f:
        f.write(data)


def png_read(path):
    """PNG 8 bits RGB/RGBA -> (w, h, BGRA). Lê os filtros do PNG (0 a 4)."""
    with open(path, "rb") as f:
        data = f.read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("PNG inválido")
    pos, idat = 8, b""
    w = h = ctype = 0
    while pos < len(data):
        n = struct.unpack(">I", data[pos:pos + 4])[0]
        k = data[pos + 4:pos + 8]
        d = data[pos + 8:pos + 8 + n]
        pos += 12 + n
        if k == b"IHDR":
            w, h, depth, ctype = struct.unpack(">IIBB", d[:10])
            if depth != 8 or ctype not in (2, 6):
                raise ValueError("PNG não suportado")
        elif k == b"IDAT":
            idat += d
    bpp = 3 if ctype == 2 else 4
    raw = zlib.decompress(idat)
    stride = w * bpp
    out = bytearray(h * stride)
    prev = bytearray(stride)
    for y in range(h):
        ft = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
            if ft == 1:
                line[i] = (line[i] + a) & 255
            elif ft == 2:
                line[i] = (line[i] + b) & 255
            elif ft == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif ft == 4:
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        out[y * stride:(y + 1) * stride] = line
        prev = line
    bgra = bytearray(w * h * 4)
    bgra[0::4], bgra[1::4], bgra[2::4] = out[2::bpp], out[1::bpp], out[0::bpp]
    bgra[3::4] = b"\xff" * (w * h)
    return w, h, bytes(bgra)


def add_sample(prof, w, h, raw, text, read=None):
    """Guarda uma amostra (print + texto certo + o que o DDOCR tinha lido) no perfil; devolve o arquivo."""
    d = sample_dir(prof)
    os.makedirs(d, exist_ok=True)
    n = 1
    used = {s["file"] for s in prof["samples"]}
    while f"{n}.png" in used or os.path.exists(os.path.join(d, f"{n}.png")):
        n += 1
    png_write(os.path.join(d, f"{n}.png"), w, h, raw)
    smp = {"file": f"{n}.png", "text": str(text).strip()[:MAX_TEXT]}
    if read is not None:
        smp["read"] = str(read).strip()[:MAX_TEXT]
    prof["samples"].append(smp)
    del prof["samples"][:-MAX_SAMPLES]
    return f"{n}.png"


def profile_samples(prof):
    """[(w, h, BGRA, texto certo, texto que o DDOCR tinha lido)] das amostras que ainda existem no disco."""
    out = []
    for smp in prof.get("samples") or []:
        try:
            out.append(png_read(os.path.join(sample_dir(prof), smp["file"])) + (smp["text"], smp.get("read")))
        except (OSError, ValueError, zlib.error):
            log_exception("amostra " + smp.get("file", "?"))
    return out


def prep_summary(prep):
    prep = prep or {}
    parts = []
    if prep.get("color"):
        parts.append(tr("só a cor {c} (tol. {t})", c=prep["color"], t=prep.get("tol", 40)))
    elif prep.get("bin"):
        parts.append(tr("preto e branco"))
    else:
        parts.append(tr("cinza com contraste"))
    parts.append(tr("aumento {k}×", k=prep["k"]) if prep.get("k") else tr("aumento automático"))
    psm = prep.get("psm")
    parts.append({7: tr("uma linha"), 6: tr("bloco de texto"), 8: tr("uma palavra"), 13: tr("linha crua")}.get(psm, tr("linhas automáticas")))
    return ", ".join(parts)


def _sample_colors(samples, limit=4):
    """Cores mais comuns nas amostras, tirando a do fundo (candidatas a cor do texto)."""
    import numpy as np
    counts = {}
    for smp in samples:
        w, h, raw = smp[:3]
        rgb = rgb_array(w, h, raw)
        q = (rgb >> 4).reshape(-1, 3)
        keys = (q[:, 0].astype(np.int32) << 8) | (q[:, 1].astype(np.int32) << 4) | q[:, 2].astype(np.int32)
        uniq, cnt = np.unique(keys, return_counts=True)
        order = np.argsort(-cnt)
        flat = rgb.reshape(-1, 3)
        for j in order[1:limit + 2]:                       # [0] = fundo
            sel = flat[keys == uniq[j]]
            col = rgb_hex(tuple(int(v) for v in sel.mean(axis=0)))
            counts[col] = counts.get(col, 0) + int(cnt[j])
    return [c for c, _ in sorted(counts.items(), key=lambda kv: -kv[1])][:limit]


def _prep_candidates(prof, samples):
    cands = [{}]
    for b in (False, True):
        for k in (0, 2, 4):
            for p in (0, 7, 8, 13):
                c = {"bin": b, "k": k, "psm": p}
                if c != {"bin": False, "k": 0, "psm": 0}:
                    cands.append(c)
    colors = [prof["color"]] if prof.get("color") else _sample_colors(samples)
    for col in colors:
        for t in ((24, 48, 80) if prof.get("color") else (32, 64)):
            for k in (0, 3):
                for p in (0, 7, 8):
                    cands.append({"color": col, "tol": t, "k": k, "psm": p})
    return cands


def train_profile(prof, samples=None, progress=None, ocr=None, stop=None):
    """Acha o preparo que melhor lê as amostras, aprende a fonte do jogo e as palavras. Muda prof e
    devolve o relatório {"n", "before", "after", "prep", "font"} (acertos exatos antes e depois)."""
    ocr = ocr or OCR
    samples = profile_samples(prof) if samples is None else samples
    n = len(samples)
    if not n:
        raise ValueError(tr("O perfil não tem amostras. Ensine pelo menos uma (print + texto certo)."))

    _, drop = learn_junk([smp for smp in samples if len(smp) > 4], {})   # palavras apagadas (não depende do preparo)

    def score(prep):
        tot, ok = 0.0, 0
        for smp in samples:
            w, h, raw, label = smp[:4]
            got = apply_drop(ocr.read_bgra(w, h, raw, prep) or "", drop)
            tot += text_similarity(got, label)
            ok += fold_text(got) == fold_text(label)
        return tot, ok

    cands = _prep_candidates(prof, samples)
    before = score({})
    best = (before[0], before[1], {})
    for i, prep in enumerate(cands[1:], 1):
        if stop is not None and stop.is_set():
            break
        if progress:
            progress(i, len(cands))
        if best[1] == n:
            break
        sc = score(prep)
        if sc[1] > best[1] or (sc[1] == best[1] and sc[0] > best[0] + 1e-6):
            best = (sc[0], sc[1], prep)
    prof["prep"] = best[2]
    junk, drop = learn_junk(samples, best[2])
    prof["junk"], prof["drop"] = junk, drop
    font = learn_font(samples, best[2], junk)
    font_ok = 0
    if font:
        test = dict(prof, font=font)
        font_ok = sum(fold_text(font_read(*smp[:3], test) or "") == fold_text(smp[3]) for smp in samples)
    prof["font"] = font if font and font_ok >= max(1, best[1]) else None
    words = {w.casefold(): w for w in prof.get("words") or []}
    for smp in samples:
        lab = smp[3]
        for w in re.findall(r"[^\W\d_]{3,}", lab):
            words.setdefault(w.casefold(), w)
    prof["words"] = sorted(words.values(), key=str.casefold)[:500]
    after = sum(fold_text(ocr.read(*smp[:3], profile=prof) or "") == fold_text(smp[3]) for smp in samples)
    letters = sorted({g["ch"] for g in (prof["font"] or {}).get("glyphs", [])})
    prof["report"] = {"n": n, "before": before[1], "after": after, "prep": prep_summary(prof["prep"]),
                      "font": "".join(letters), "date": datetime.now().isoformat(timespec="seconds")}
    return prof["report"]


# ---------------------------------------------------------------- ícones (corações) e barra
ICON_STEPS = (1.0, 0.5, 0.25)


def count_icons(w, h, raw, cfg):
    """(cheios, total) de ícones na região: cheio = pixels da cor "full"; vazio = cor "empty" (opcional).
    Frações (meio coração, quarto) pela quantidade de pixels cheios comparada com um ícone inteiro."""
    import numpy as np
    rgb = rgb_array(w, h, raw)
    full = color_mask(rgb, cfg["full"], cfg.get("tol", 40))
    anyc = full | color_mask(rgb, cfg["empty"], cfg.get("tol", 40)) if cfg.get("empty") else full
    blobs = []
    for y0, y1 in _runs(anyc.any(axis=1), gap=3):
        for x0, x1 in _runs(anyc[y0:y1].any(axis=0), gap=2):
            blobs.append((y0, y1, x0, x1))
    if not blobs:
        return 0.0, 0
    med = float(np.median([b[3] - b[2] for b in blobs]))
    icons = []
    for y0, y1, x0, x1 in blobs:
        bw = x1 - x0
        if bw < 0.25 * med:
            continue                                       # sujeira
        k = int(round(bw / med)) if bw > 1.5 * med else 1  # ícones encostados
        for j in range(k):
            icons.append((y0, y1, x0 + j * bw // k, x0 + (j + 1) * bw // k))
    fills = [int(full[y0:y1, x0:x1].sum()) for y0, y1, x0, x1 in icons]
    ref = cfg.get("ref") or max(fills or [0])
    step = cfg.get("step", 0.5) or 1.0
    got = 0.0
    if ref:
        for f in fills:
            got += min(1.0, round((f / ref) / step) * step)
    return got, len(icons)


def measure_bar(w, h, raw, cfg):
    """Porcentagem da barra preenchida com a cor "full" (deitada ou em pé, conforme a região)."""
    m = color_mask(rgb_array(w, h, raw), cfg["full"], cfg.get("tol", 40))
    prof = m.mean(axis=0) if w >= h else m.mean(axis=1)
    filled = int((prof >= 0.3).sum())
    total = cfg.get("ref") or len(prof)
    return max(0.0, min(100.0, 100.0 * filled / max(1, total)))


def read_image_value(mode, w, h, raw, cfg):
    """Texto que vai para a variável: ícones "2.75/4"; barra "70"."""
    if mode == "icons":
        got, total = count_icons(w, h, raw, cfg)
        return f"{format_number(got)}/{total}"
    return format_number(round(measure_bar(w, h, raw, cfg), 1))


# ---------------------------------------------------------------------------
# Formato das macros
# ---------------------------------------------------------------------------
STEP_TYPES = ("move", "mouse_down", "mouse_up", "wheel", "key_down", "key_up", "wait",
              "group", "if", "while", "for", "when", "end", "goto", "else", "set_var", "add_var", "read_var")
VAR_STEPS = ("set_var", "add_var", "read_var")
MOUSE_TYPES = ("move", "mouse_down", "mouse_up", "wheel")
KEY_TYPES = ("key_down", "key_up")
# Blocos: o passo de início abre um grupo que vai até o passo "end" correspondente (como parênteses).
#   group = só organiza; if = entra se a condição for verdadeira, senão pula o bloco;
#   while = repete o bloco enquanto a condição for verdadeira; for = repete o bloco "count" vezes (0 = sem parar)
#   when ("Quando") = checa a condição a cada "every" ms, por até "limit" ms: entra assim que for verdadeira;
#   se o tempo acabar, pula o bloco (como um "if" falso)
#   else ("Senão") = marcador opcional direto dentro de um "if" ou "when": falso pula para depois dele;
#   verdadeiro roda até ele e pula para o fim do bloco. No máximo um por bloco.
BLOCK_TYPES = ("group", "if", "while", "for", "when")
COND_BLOCKS = ("if", "while", "when")
ELSE_BLOCKS = ("if", "when")
BLOCK_NAMES = {"group": "Grupo", "if": "Se", "while": "Enquanto", "for": "Repetir", "when": "Quando"}
WHEN_EVERY_MIN, WHEN_EVERY_DEFAULT, WHEN_LIMIT_DEFAULT = 100, 100, 5000
# Condição "imagem na tela": compara a cor de pixels
COND_OPS = ("and", "or", "xor", "xand", "not")
COND_OP_LABELS = {"and": "E (AND): todos os pixels batem",
                  "or": "OU (OR): pelo menos um bate",
                  "xor": "XOR: exatamente um bate",
                  "xand": "XAND: todos iguais (todos batem ou nenhum bate)",
                  "not": "NÃO (NOT): nenhum bate"}
COND_OP_SHORT = {"and": "E", "or": "OU", "xor": "XOR", "xand": "XAND", "not": "NÃO"}
MAX_PIXELS = 64


# Tipos de condição: "image" (cor de pixels; é o formato antigo, sem a chave "kind"), "text" (texto numa
# região da tela, lido por OCR) e "var" (compara uma variável da macro com um valor)
COND_KINDS = ("image", "text", "var")
COND_KIND_LABELS = {"image": "Imagem (cor de pixels)", "text": "Texto na tela (OCR)", "var": "Variável"}
VAR_OPS = ("==", "!=", "<", ">", "<=", ">=", "contains")
VAR_OP_LABELS = {"==": "=", "!=": "≠", "<": "<", ">": ">", "<=": "≤", ">=": "≥", "contains": "contém"}
MAX_TEXT = 200
# "Variável: ler da tela": texto (OCR), só números (OCR), ícones (cheios/total) ou barra (porcentagem)
READ_MODES = ("text", "digits", "icons", "bar")
READ_MODE_LABELS = {"text": "Texto (OCR)", "digits": "Só números (OCR)",
                    "icons": "Ícones, ex.: corações (cheios/total)", "bar": "Barra, ex.: vida (porcentagem)"}


def normalize_profile_name(name):
    return " ".join(str(name or "").split())[:40]


def normalize_look(look, mode):
    """Como ler ícones/barra: cor cheia, cor vazia (ícones), tolerância, fração mínima e referência."""
    look = look if isinstance(look, dict) else {}

    def col(v):
        return rgb_hex(hex_rgb(v)) if v else None
    out = {"full": col(look.get("full")), "tol": _to_int(look.get("tol", 40), tr("tolerância"), 0, 255),
           "ref": _to_int(look.get("ref", 0), "ref", 0, 10_000_000)}
    if mode == "icons":
        out["empty"] = col(look.get("empty"))
        step = look.get("step", 0.5)
        out["step"] = step if step in ICON_STEPS else 0.5
    return out


def normalize_region(r):
    """{"x", "y", "w", "h"} (w/h 0 = região ainda não escolhida)."""
    r = r if isinstance(r, dict) else {}
    return {"x": _to_int(r.get("x", 0), "x"), "y": _to_int(r.get("y", 0), "y"),
            "w": _to_int(r.get("w", 0), tr("largura"), 0, 20000), "h": _to_int(r.get("h", 0), tr("altura"), 0, 20000)}


def var_key(name):
    return str(name or "").strip().lower()


def normalize_var_name(name):
    n = " ".join(str(name or "").split())[:40]
    if not n:
        raise ValueError(tr("Dê um nome à variável."))
    return n


def normalize_cond(c):
    c = c if isinstance(c, dict) else {}
    kind = c.get("kind") if c.get("kind") in COND_KINDS else "image"
    if kind == "text":
        out = {"kind": "text", "region": normalize_region(c.get("region")),
               "text": str(c.get("text") or "")[:MAX_TEXT], "not": c.get("not") is True}
        if normalize_profile_name(c.get("profile")):
            out["profile"] = normalize_profile_name(c.get("profile"))
        fz = c.get("fuzzy", 0)
        if isinstance(fz, int) and 1 <= fz <= 3:
            out["fuzzy"] = fz
        return out
    if kind == "var":
        return {"kind": "var", "name": " ".join(str(c.get("name") or "").split())[:40],
                "op": c.get("op") if c.get("op") in VAR_OPS else "==", "value": str(c.get("value") or "")[:MAX_TEXT]}
    op = c.get("op") if c.get("op") in COND_OPS else "and"
    tol = _to_int(c.get("tol", 8), tr("tolerância"), 0, 255)
    pixels = []
    for p in (c.get("pixels") or [])[:MAX_PIXELS]:
        if not isinstance(p, dict):
            raise ValueError(tr("pixel inválido na condição"))
        pixels.append({"x": _to_int(p.get("x"), "x"), "y": _to_int(p.get("y"), "y"),
                       "color": rgb_hex(hex_rgb(p.get("color", "")))})
    return {"op": op, "tol": tol, "pixels": pixels}


def cond_kind(cond):
    return cond.get("kind", "image") if isinstance(cond, dict) else "image"


def fold_text(s):
    """Para comparar textos: minúsculas, sem acentos e sem espaços (o OCR às vezes separa letras)."""
    s = unicodedata.normalize("NFKD", str(s or ""))
    return "".join(ch for ch in s.casefold() if not unicodedata.combining(ch) and not ch.isspace())


_NUM_RE = re.compile(r"[-+]?\d+(?:[.,]\d+)?")


def to_number(s, first=False):
    """Número do texto (vírgula ou ponto decimal). first=True: o primeiro número que aparecer
    (para textos lidos da tela, ex.: "HP 30/100" -> 30). None se não tiver."""
    s = str(s if s is not None else "").strip()
    m = _NUM_RE.fullmatch(s) or (_NUM_RE.search(s) if first else None)
    if not m:
        return None
    try:
        return float(m.group(0).replace(",", "."))
    except ValueError:
        return None


def format_number(v):
    return str(int(v)) if float(v).is_integer() else repr(round(v, 6))


def var_compare(cur, op, want):
    """Compara o valor atual da variável com o valor da condição. Número com número quando o valor da
    condição é um número; senão, texto (sem diferenciar maiúsculas e acentos)."""
    if op == "contains":
        return fold_text(want) in fold_text(cur)
    b = to_number(want)
    a = to_number(cur, first=True) if b is not None else None
    if a is not None and b is not None:
        return {"==": a == b, "!=": a != b, "<": a < b, ">": a > b, "<=": a <= b, ">=": a >= b}[op]
    if op in ("==", "!="):
        same = fold_text(cur) == fold_text(want)
        return same if op == "==" else not same
    return False


def eval_cond(cond, read=screen_colors, variables=None, ocr=None):
    """(resultado, detalhe). Imagem: detalhe = [bateu?] por pixel; sem pixels = falso (um 'Enquanto' vazio
    não repete para sempre). Texto: detalhe = texto lido (None se o OCR falhou). Variável: valor atual."""
    kind = cond_kind(cond)
    if kind == "text":
        r = cond.get("region") or {}
        want = fold_text(cond.get("text"))
        if not want or r.get("w", 0) <= 0 or r.get("h", 0) <= 0:
            return False, None
        kw = {"profile": cond["profile"]} if cond.get("profile") else {}
        got = (ocr or OCR.read_region)(r, **kw)
        found = got is not None and text_found(got, cond.get("text"), cond.get("fuzzy", 0))
        return (not found if cond.get("not") and got is not None else found), got
    if kind == "var":
        cur = (variables or {}).get(var_key(cond.get("name")), "")
        return var_compare(cur, cond.get("op", "=="), cond.get("value", "")), cur
    pix = cond.get("pixels") or []
    if not pix:
        return False, []
    tol = cond.get("tol", 0)
    got = read([(p["x"], p["y"]) for p in pix])
    hits = []
    for p, g in zip(pix, got):
        want = hex_rgb(p["color"])
        hits.append(g is not None and all(abs(a - b) <= tol for a, b in zip(g, want)))
    n, op = sum(hits), cond.get("op", "and")
    res = {"and": n == len(hits), "or": n > 0, "xor": n == 1,
           "xand": n == len(hits) or n == 0, "not": n == 0}[op]
    return res, hits


def region_summary(r):
    if not r or r.get("w", 0) <= 0 or r.get("h", 0) <= 0:
        return tr("região não escolhida")
    return tr("({x}, {y}) {w}×{h}", x=r["x"], y=r["y"], w=r["w"], h=r["h"])


def cond_summary(cond):
    kind = cond_kind(cond)
    if kind == "text":
        if not cond.get("text"):
            return tr("texto: nada para procurar (sempre falso)")
        key = "texto: NÃO tem \"{t}\" em {r}" if cond.get("not") else "texto: \"{t}\" em {r}"
        extra = []
        if cond.get("profile"):
            extra.append(tr("perfil {p}", p=cond["profile"]))
        if cond.get("fuzzy"):
            extra.append(tr("aceita parecido"))
        return tr(key, t=cond["text"], r=region_summary(cond.get("region"))) + (
            "  (" + ", ".join(extra) + ")" if extra else "")
    if kind == "var":
        if not cond.get("name"):
            return tr("variável: sem nome (sempre falso)")
        return tr("variável: {name} {op} {value}", name=cond["name"], op=tr(VAR_OP_LABELS[cond.get("op", "==")]),
                  value=cond.get("value", "") if cond.get("value", "") != "" else "\"\"")
    pix = cond.get("pixels") or []
    if not pix:
        return tr("imagem: nenhum pixel (sempre falso)")
    if len(pix) == 1:
        p = pix[0]
        if cond.get("op") == "not":
            s = tr("imagem: NÃO ({x}, {y}) = {color}", x=p["x"], y=p["y"], color=p["color"])
        else:
            s = tr("imagem: ({x}, {y}) = {color}", x=p["x"], y=p["y"], color=p["color"])
    else:
        s = tr("imagem: {n} pixels, {op}", n=len(pix), op=COND_OP_SHORT[cond.get("op", "and")])
    return s + (tr(", tol. {tol}", tol=cond["tol"]) if cond.get("tol") else "")


def macro_var_names(steps):
    """Nomes de variáveis usados na macro (passos de variável e condições), na ordem em que aparecem."""
    seen = {}
    for st in steps:
        name = st.get("name") if st["type"] in VAR_STEPS else None
        if st["type"] in COND_BLOCKS and cond_kind(st.get("cond")) == "var":
            name = st["cond"].get("name")
        if name and var_key(name) not in seen:
            seen[var_key(name)] = name
    return list(seen.values())


def uses_ocr(steps):
    return any((st["type"] == "read_var" and st.get("mode", "text") in ("text", "digits"))
               or (st["type"] in COND_BLOCKS and cond_kind(st.get("cond")) == "text") for st in steps)


def block_pairs(steps):
    """{início: fim, fim: início} e a lista de índices sem par (blocos quebrados, ou "Senão"
    fora de um "Se" / segundo "Senão" no mesmo "Se")."""
    stack, pairs, bad, with_else = [], {}, [], set()
    for i, s in enumerate(steps):
        t = s["type"]
        if t in BLOCK_TYPES:
            stack.append(i)
        elif t == "end":
            if stack:
                j = stack.pop()
                pairs[j], pairs[i] = i, j
            else:
                bad.append(i)
        elif t == "else":
            if stack and steps[stack[-1]]["type"] in ELSE_BLOCKS and stack[-1] not in with_else:
                with_else.add(stack[-1])
            else:
                bad.append(i)
    return pairs, sorted(bad + stack)


def else_map(steps):
    """{índice do "Se"/"Quando": índice do "Senão" dele} (só os válidos)."""
    stack, out = [], {}
    for i, s in enumerate(steps):
        t = s["type"]
        if t in BLOCK_TYPES:
            stack.append(i)
        elif t == "end":
            if stack:
                stack.pop()
        elif t == "else" and stack and steps[stack[-1]]["type"] in ELSE_BLOCKS and stack[-1] not in out:
            out[stack[-1]] = i
    return out


def open_block_at(steps, idx):
    """Índice do bloco mais interno aberto na posição idx (onde um passo novo entraria); None = fora."""
    stack = []
    for i, s in enumerate(steps[:idx]):
        if s["type"] in BLOCK_TYPES:
            stack.append(i)
        elif s["type"] == "end" and stack:
            stack.pop()
    return stack[-1] if stack else None


def repair_blocks(steps):
    """Conserta blocos quebrados na própria lista: 'fim' sem início sai; início sem fim ganha um 'fim' no final."""
    _, bad = block_pairs(steps)
    if not bad:
        return 0
    starts = [i for i in bad if steps[i]["type"] in BLOCK_TYPES]
    for i in reversed([i for i in bad if steps[i]["type"] in ("end", "else")]):
        del steps[i]
    for _ in starts:
        steps.append({"wait": 0, "type": "end"})
    return len(bad)


def strip_orphans(steps):
    """Para copiar: tira inícios/fins de bloco que ficaram sem o par."""
    _, bad = block_pairs(steps)
    bad = set(bad)
    return [s for i, s in enumerate(steps) if i not in bad]
# Como reproduzir o mouse:
#   auto = posição na tela, mas movimento relativo nos trechos gravados com o cursor
#          escondido (câmera de jogo 3D); abs = sempre posição; rel = sempre relativo
MOUSE_MODES = ("auto", "abs", "rel")
MOUSE_MODE_LABELS = {"auto": "Automático", "abs": "Posição na tela", "rel": "Relativo (câmera 3D)"}


def _to_int(value, field, minimum=None, maximum=None):
    if isinstance(value, bool) or value is None:
        raise ValueError(tr("'{field}' inválido", field=field))
    if isinstance(value, str):
        value = value.strip()
    try:
        v = int(round(float(value)))
    except (TypeError, ValueError):
        raise ValueError(tr("'{field}' precisa ser um número inteiro", field=field))
    if minimum is not None and v < minimum:
        raise ValueError(tr("'{field}' precisa ser no mínimo {minimum}", field=field, minimum=minimum))
    if maximum is not None and v > maximum:
        raise ValueError(tr("'{field}' precisa ser no máximo {maximum}", field=field, maximum=maximum))
    return v


def normalize_step(st):
    if not isinstance(st, dict):
        raise ValueError(tr("passo não é um objeto"))
    t = st.get("type")
    if t not in STEP_TYPES:
        raise ValueError(tr("tipo de passo desconhecido: {t!r}", t=t))
    out = {"wait": _to_int(st.get("wait", 0), "wait", 0), "type": t}
    if t in MOUSE_TYPES:
        out["x"] = _to_int(st.get("x"), "x")
        out["y"] = _to_int(st.get("y"), "y")
        if t == "move" and (st.get("dx") is not None or st.get("dy") is not None):
            out["dx"] = _to_int(st.get("dx", 0), "dx")
            out["dy"] = _to_int(st.get("dy", 0), "dy")
        if st.get("cam"):
            out["cam"] = True
    if t in ("mouse_down", "mouse_up"):
        b = st.get("button", "left")
        if b not in BUTTONS:
            raise ValueError(tr("botão desconhecido: {b!r}", b=b))
        out["button"] = b
    if t == "wheel":
        out["delta"] = _to_int(st.get("delta", 120), "delta", -32768, 32767)
        out["horizontal"] = bool(st.get("horizontal", False))
    if t in KEY_TYPES:
        vk = _to_int(st.get("vk"), "vk", 1, 254)
        scan = st.get("scan")
        scan = _to_int(scan, "scan", 0, 0xFFFF) if scan is not None else user32.MapVirtualKeyW(vk, 0)
        out["vk"] = vk
        out["scan"] = scan
        out["ext"] = bool(st.get("ext", vk in EXT_VKS))
    if t in BLOCK_TYPES:
        out["name"] = str(st.get("name") or "").strip()[:80]
        if st.get("collapsed"):
            out["collapsed"] = True
    if t in COND_BLOCKS:
        out["cond"] = normalize_cond(st.get("cond"))
    if t == "for":
        out["count"] = _to_int(st.get("count", 2), tr("vezes"), 0)
    if t == "when":
        # macro antiga com menos que o mínimo sobe para o mínimo (não dá erro ao abrir)
        out["every"] = max(WHEN_EVERY_MIN, _to_int(st.get("every", WHEN_EVERY_DEFAULT), tr("checar a cada (ms)"),
                                                   1, 3600000))
        out["limit"] = _to_int(st.get("limit", WHEN_LIMIT_DEFAULT), tr("tempo máximo (ms)"), 0, 86400000)
    if t == "goto":
        out["target"] = _to_int(st.get("target", 1), tr("passo de destino"), 1)
    if t in VAR_STEPS:
        out["name"] = normalize_var_name(st.get("name"))
    if t == "set_var":
        out["value"] = str(st.get("value") if st.get("value") is not None else "")[:MAX_TEXT]
    if t == "add_var":
        n = to_number(st.get("amount", 1))
        if n is None:
            raise ValueError(tr("'{field}' precisa ser um número", field=tr("somar")))
        out["amount"] = int(n) if n.is_integer() else n
    if t == "read_var":
        out["region"] = normalize_region(st.get("region"))
        mode = st.get("mode") if st.get("mode") in READ_MODES else "text"
        out["mode"] = mode
        if mode in ("text", "digits") and normalize_profile_name(st.get("profile")):
            out["profile"] = normalize_profile_name(st.get("profile"))
        if mode in ("text", "digits"):
            pick = " ".join(str(st.get("pick") or "").split())[:80]
            if pick:
                out["pick"] = pick
            if st.get("roman"):
                out["roman"] = True
        if mode in ("icons", "bar"):
            out["look"] = normalize_look(st.get("look"), mode)
    return out


def normalize_macro(d):
    if not isinstance(d, dict):
        raise ValueError(tr("o arquivo não contém uma macro"))
    steps = d.get("steps")
    if not isinstance(steps, list):
        raise ValueError(tr("a macro não tem a lista 'steps'"))
    m = {
        "format": FILE_FORMAT,
        "name": str(d.get("name") or tr("Macro sem nome")).strip() or tr("Macro sem nome"),
        "created": str(d.get("created") or datetime.now().isoformat(timespec="seconds")),
        "repeat": _to_int(d.get("repeat", 1), "repeat", 0),
        "repeat_wait_ms": _to_int(d.get("repeat_wait_ms", 0), "repeat_wait_ms", 0),
        "start_wait_ms": _to_int(d.get("start_wait_ms", 0), "start_wait_ms", 0),
        "mouse_mode": d.get("mouse_mode") if d.get("mouse_mode") in MOUSE_MODES else "auto",
        "done_sound": d.get("done_sound") is True,   # dois bipes ao concluir (padrão: não)
    }
    scr = d.get("screen")
    if isinstance(scr, dict):
        try:
            m["screen"] = {k: int(v) for k, v in scr.items() if k in ("x", "y", "w", "h", "dpi")}
        except (TypeError, ValueError):
            pass
    norm = []
    for i, st in enumerate(steps, 1):
        try:
            norm.append(normalize_step(st))
        except ValueError as e:
            raise ValueError(tr("passo {i}: {e}", i=i, e=e))
    repair_blocks(norm)
    m["steps"] = norm
    return m


def new_macro(name, steps=None, screen=None):
    m = {"format": FILE_FORMAT, "name": name,
         "created": datetime.now().isoformat(timespec="seconds"),
         "repeat": 1, "repeat_wait_ms": 0, "start_wait_ms": 0, "mouse_mode": "auto", "done_sound": False}
    if screen:
        m["screen"] = screen
    m["steps"] = steps or []
    return m


def dump_macro(m):
    """JSON legível: cabeçalho indentado e um passo por linha."""
    lines = ["{"]
    for k, v in m.items():
        if k != "steps":
            lines.append(f"  {json.dumps(k)}: {json.dumps(v, ensure_ascii=False)},")
    lines.append('  "steps": [')
    lines.append(",\n".join("    " + json.dumps(s, ensure_ascii=False) for s in m.get("steps", [])))
    lines.append("  ]")
    lines.append("}")
    return "\n".join(lines) + "\n"


def macro_duration_ms(m):
    return sum(s["wait"] for s in m["steps"])


def fmt_s(ms):
    t = f"{ms / 1000:.3f}"
    return t.replace(".", ",") if LANG == "pt" else t   # vírgula decimal só em português


def fmt_dur(ms):
    if ms < 60000:
        t = f"{ms / 1000:.1f} s"
        return t.replace(".", ",") if LANG == "pt" else t
    mins, rest = divmod(ms, 60000)
    return f"{mins} min {rest / 1000:.0f} s"


def write_atomic(path, text):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
        f.flush()
        os.fsync(f.fileno())    # no disco antes de trocar: falta de energia não deixa o arquivo vazio
    os.replace(tmp, path)


FOLDER_PREFIX = "pasta:"   # id das pastas da biblioteca (":" não existe em nome de arquivo de macro)


def is_folder(iid):
    return str(iid).startswith(FOLDER_PREFIX)


_BAD_FILE_CHARS = re.compile(r'[<>:"/\\|?*\x00-\x1f]')
_RESERVED_FILE_NAMES = {"con", "prn", "aux", "nul"} | {f"com{i}" for i in range(1, 10)} | {f"lpt{i}" for i in range(1, 10)}


def safe_filename(name, fallback="Macro"):
    """Nome que o Windows aceita como arquivo ou pasta (sem < > : " / \\ | ? *, sem ponto ou espaço no fim)."""
    s = _BAD_FILE_CHARS.sub("_", str(name or "")).strip().rstrip(". ")
    s = s[:80].rstrip(". ") or fallback
    if s.split(".")[0].lower() in _RESERVED_FILE_NAMES:
        s = "_" + s
    return s


class Library:
    """Macros em macros\\<nome>.json; as de uma pasta do programa em macros\\<pasta>\\<nome>.json.
    O id de cada macro (teclas F, ordem, pastas no config.json) fica dentro do arquivo ("id")."""

    def __init__(self):
        self.macros = {}
        self.order = []   # ordem do nível de cima: macros e pastas (config.json "lib_order")
        self.folders = {}  # pasta -> {"name", "open", "items": [macros na ordem]} (config.json "folders")
        self.files = {}    # macro -> caminho do arquivo dela agora
        self.disk_dir = {}  # macro -> pasta (dentro de macros) onde o arquivo estava ao abrir ("" = macros)
        self.empty_dirs = []   # pastas vazias achadas em macros ao abrir
        self.dirty = set()     # macros cujo arquivo precisa ser regravado (id novo)
        self.broken = []       # arquivos .json que não abriram: o nome fica reservado (não é sobrescrito)

    def load_all(self):
        errors = []
        os.makedirs(MACROS_DIR, exist_ok=True)
        trash = os.path.normcase(os.path.abspath(TRASH_DIR))
        found = []
        for root, dirs, files in os.walk(MACROS_DIR):
            dirs[:] = sorted(d for d in dirs if os.path.normcase(os.path.abspath(os.path.join(root, d))) != trash
                             and not d.startswith("."))
            rel = os.path.relpath(root, MACROS_DIR)
            top = "" if rel == "." else rel.split(os.sep)[0]
            if top and not files and not dirs and rel == top:
                self.empty_dirs.append(top)
            names = {f.lower() for f in files}
            for fn in sorted(files):
                if fn.lower().endswith(".json.moving"):
                    # sobrou de uma organização interrompida (sync_files): volta a ser .json
                    base, n = fn[:-12], 2
                    new = base + ".json"
                    while new.lower() in names:
                        new, n = f"{base} ({n}).json", n + 1
                    try:
                        os.replace(os.path.join(root, fn), os.path.join(root, new))
                    except OSError as e:
                        errors.append(f"{os.path.relpath(os.path.join(root, fn), MACROS_DIR)}: {e}")
                        continue
                    names.add(new.lower())
                    found.append((top, os.path.join(root, new), new))
                elif fn.lower().endswith(".json"):
                    found.append((top, os.path.join(root, fn), fn))
        self.broken = []
        for top, p, fn in found:
            try:
                with open(p, encoding="utf-8") as f:
                    raw = json.load(f)
                m = normalize_macro(raw)
            except Exception as e:
                errors.append(f"{os.path.relpath(p, MACROS_DIR)}: {e}")
                self.broken.append(p)
                continue
            mid = raw.get("id") if isinstance(raw.get("id"), str) and raw.get("id").strip() else fn[:-5]
            if mid in self.macros or is_folder(mid):        # id repetido (arquivo copiado): ganha um novo
                mid = self.new_id()
                self.dirty.add(mid)
            elif raw.get("id") != mid:
                self.dirty.add(mid)                         # arquivo antigo, sem o id dentro
            self.macros[mid] = m
            self.files[mid] = p
            self.disk_dir[mid] = top
        return errors

    # ------------------------------------------------ arquivos e pastas no disco
    def folder_dirs(self):
        """pasta do programa -> nome da pasta no disco (único, sem repetir "trash")."""
        out, used = {}, {os.path.basename(TRASH_DIR).lower()}
        for fid in self.folders:
            base = safe_filename(self.folders[fid]["name"], "Folder")
            name, n = base, 2
            while name.lower() in used:
                name, n = f"{base} ({n})", n + 1
            used.add(name.lower())
            out[fid] = name
        return out

    def plan_paths(self):
        """macro -> caminho onde o arquivo dela deve ficar (nome da macro; "(2)" se repetir na mesma pasta)."""
        dirs = self.folder_dirs()
        used, out = {}, {}
        for p in self.broken:    # arquivo que não abriu: nenhuma macro grava por cima dele
            used.setdefault(os.path.normcase(os.path.dirname(p)), set()).add(os.path.basename(p)[:-5].lower())
        for e, kids in self.layout():
            for mid in ([e] if kids is None else kids):
                if mid not in self.macros:
                    continue
                d = os.path.join(MACROS_DIR, dirs[e]) if kids is not None else MACROS_DIR
                base = safe_filename(self.macros[mid]["name"])
                name, n = base, 2
                taken = used.setdefault(os.path.normcase(d), set())
                while name.lower() in taken:
                    name, n = f"{base} ({n})", n + 1
                taken.add(name.lower())
                out[mid] = os.path.join(d, name + ".json")
        return out

    def adopt_disk_layout(self, all_macros=True):
        """O que está no disco vale: a macro que está na pasta X do disco fica na pasta X do programa
        (criada se não existir); a que está solta em macros sai da pasta. all_macros=False: só as que estão
        numa pasta do disco e em nenhuma pasta do programa (1ª vez, vindo dos arquivos antigos)."""
        dirs = self.folder_dirs()
        by_dir = {v.lower(): k for k, v in dirs.items()}
        for f in self.empty_dirs:
            if all_macros and f.lower() not in by_dir:
                fid = self.new_folder(f)
                by_dir[f.lower()] = fid
        for mid in list(self.macros):
            d = self.disk_dir.get(mid, "")
            cur = self.folder_of(mid)
            cur_dir = dirs.get(cur, "") if cur else ""
            if d.lower() == cur_dir.lower() or (not all_macros and (cur or not d)):
                continue
            if d:
                fid = by_dir.get(d.lower())
                if fid is None:
                    fid = self.new_folder(d)
                    by_dir[d.lower()] = fid
                    dirs[fid] = d
                self.place(mid, folder=fid)
            else:
                self.place(mid)

    def sync_files(self):
        """Põe cada arquivo onde ele deve ficar (renomeou a macro ou a pasta, mudou de pasta...). Nunca apaga
        arquivo de macro: move. Pastas que ficaram vazias e não são de nenhuma pasta do programa saem."""
        plan = self.plan_paths()
        moving = {}
        for mid, new in plan.items():
            old = self.files.get(mid)
            if old and os.path.normcase(old) == os.path.normcase(new) and old == new and mid not in self.dirty:
                continue
            if old and os.path.exists(old):
                tmp = old + ".moving"
                os.replace(old, tmp)
                moving[mid] = tmp
        for d in set(os.path.dirname(p) for p in plan.values()) | {os.path.join(MACROS_DIR, v) for v in self.folder_dirs().values()}:
            os.makedirs(d, exist_ok=True)
        for mid, new in plan.items():
            if mid in moving or mid in self.dirty or not self.files.get(mid):
                self.files[mid] = new
                self.save(mid)
                if mid in moving:
                    os.remove(moving[mid])
        self.dirty.clear()
        keep = {v.lower() for v in self.folder_dirs().values()} | {os.path.basename(TRASH_DIR).lower()}
        try:
            for d in os.listdir(MACROS_DIR):
                p = os.path.join(MACROS_DIR, d)
                if os.path.isdir(p) and d.lower() not in keep and not os.listdir(p):
                    os.rmdir(p)
        except OSError:
            pass

    def layout(self):
        """[(macro, None) ou (pasta, [macros])] na ordem da tela. Macros novas (fora da ordem)
        vão para o fim, por data; cada macro aparece uma vez só."""
        placed, out = set(), []

        def folder(fid):
            kids = [m for m in self.folders[fid]["items"] if m in self.macros and m not in placed]
            placed.add(fid)
            placed.update(kids)
            out.append((fid, kids))
        for e in self.order:
            if e in placed:
                continue
            if is_folder(e):
                if e in self.folders:
                    folder(e)
            elif e in self.macros:
                placed.add(e)
                out.append((e, None))
        for fid in self.folders:
            if fid not in placed:
                folder(fid)
        out += [(mid, None) for mid in sorted(self.macros) if mid not in placed]
        return out

    def set_layout(self, layout):
        self.order = [e for e, _ in layout]
        for e, kids in layout:
            if kids is not None and e in self.folders:
                self.folders[e]["items"] = list(kids)

    def folder_of(self, mid):
        return next((fid for fid, f in self.folders.items() if mid in f["items"]), None)

    def place(self, mid, folder=None, after=None):
        """Põe a macro dentro da pasta (no fim) ou logo depois de outra macro (mesma pasta)."""
        lay = [(e, None if k is None else [x for x in k if x != mid]) for e, k in self.layout() if e != mid]
        if after is not None:
            for e, kids in lay:
                if kids is not None and after in kids:
                    kids.insert(kids.index(after) + 1, mid)
                    break
            else:
                i = next((i for i, (e, _) in enumerate(lay) if e == after), len(lay) - 1)
                lay.insert(i + 1, (mid, None))
        elif folder in self.folders:
            next(k for e, k in lay if e == folder).append(mid)
        else:
            lay.append((mid, None))
        self.set_layout(lay)

    def new_folder(self, name):
        n = 1
        while f"{FOLDER_PREFIX}{n}" in self.folders:
            n += 1
        fid = f"{FOLDER_PREFIX}{n}"
        self.folders[fid] = {"name": name, "open": True, "items": []}
        return fid

    def remove_folder(self, fid):
        """Apaga só a pasta: as macros dela ficam no mesmo lugar, fora de pasta."""
        lay = []
        for e, kids in self.layout():
            if e == fid:
                lay += [(m, None) for m in kids]
            else:
                lay.append((e, kids))
        self.folders.pop(fid, None)
        self.set_layout(lay)

    def folder_name(self, base=None):
        base = base or tr("Nova pasta")
        names = {f["name"] for f in self.folders.values()}
        name, n = base, 2
        while name in names:
            name, n = f"{base} {n}", n + 1
        return name

    def path(self, mid):
        p = self.files.get(mid)
        if not p:
            p = self.plan_paths().get(mid) or os.path.join(MACROS_DIR, safe_filename(self.macros[mid]["name"]) + ".json")
            self.files[mid] = p
        return p

    def save(self, mid):
        p = self.path(mid)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        write_atomic(p, dump_macro({"format": self.macros[mid].get("format", FILE_FORMAT), "id": mid,
                                    **{k: v for k, v in self.macros[mid].items() if k != "format"}}))

    def new_id(self):
        base = "macro_" + datetime.now().strftime("%Y%m%d_%H%M%S")
        mid, n = base, 2
        while mid in self.macros or mid in self.files:
            mid, n = f"{base}_{n}", n + 1
        return mid

    def add(self, m):
        mid = self.new_id()
        self.macros[mid] = m
        self.save(mid)
        return mid

    def next_name(self):
        names = {m["name"] for m in self.macros.values()}
        n = 1
        while tr("Macro {n}", n=n) in names:
            n += 1
        return tr("Macro {n}", n=n)

    def trash(self, mid):
        """Não apaga: move o arquivo para macros\\trash."""
        os.makedirs(TRASH_DIR, exist_ok=True)
        src = self.files.get(mid)
        if src and os.path.exists(src):
            name = safe_filename(self.macros[mid]["name"]) if mid in self.macros else mid
            base = f"{name}__deleted_{datetime.now():%Y%m%d_%H%M%S}"
            dst, n = os.path.join(TRASH_DIR, base + ".json"), 2
            while os.path.exists(dst):   # duas macros de mesmo nome excluídas no mesmo segundo
                dst, n = os.path.join(TRASH_DIR, f"{base} ({n}).json"), n + 1
            os.replace(src, dst)
        self.files.pop(mid, None)
        self.macros.pop(mid, None)
        if mid in self.order:
            self.order.remove(mid)
        for f in self.folders.values():
            if mid in f["items"]:
                f["items"].remove(mid)


TRASH_REMIND_COUNT = 20       # lembra de esvaziar a trash com 20 macros ou mais...
TRASH_REMIND_DAYS = 30        # ...ou quando a mais antiga tem 30 dias
TRASH_SNOOZE_DAYS = 14        # "Agora não": pergunta de novo só depois de 14 dias


def trash_items():
    """Arquivos da pasta macros\\trash: [(caminho, data da exclusão em segundos)]."""
    try:
        names = os.listdir(TRASH_DIR)
    except OSError:
        return []
    out = []
    for n in names:
        p = os.path.join(TRASH_DIR, n)
        if os.path.isfile(p):
            out.append((p, os.path.getmtime(p)))
    return out


class _SHFILEOPSTRUCTW(ctypes.Structure):
    _fields_ = [("hwnd", wintypes.HWND), ("wFunc", wintypes.UINT), ("pFrom", ctypes.c_void_p),
                ("pTo", ctypes.c_void_p), ("fFlags", ctypes.c_ushort), ("fAnyOperationsAborted", wintypes.BOOL),
                ("hNameMappings", ctypes.c_void_p), ("lpszProgressTitle", ctypes.c_void_p)]


def to_recycle_bin(paths):
    """Manda os arquivos para a Lixeira do Windows (dá para restaurar de lá). True se deu certo."""
    paths = [os.path.abspath(p) for p in paths if os.path.exists(p)]
    if not paths:
        return True
    text = "\0".join(paths) + "\0\0"
    buf = ctypes.create_unicode_buffer(text, len(text) + 1)
    # FO_DELETE = 3; FOF_ALLOWUNDO (Lixeira) | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI
    op = _SHFILEOPSTRUCTW(None, 3, ctypes.cast(buf, ctypes.c_void_p), None, 0x40 | 0x10 | 0x04 | 0x400, False,
                          None, None)
    ok = ctypes.windll.shell32.SHFileOperationW(ctypes.byref(op)) == 0 and not op.fAnyOperationsAborted
    return ok and not any(os.path.exists(p) for p in paths)


DEFAULT_CFG = {"slots": {}, "hotkeys_enabled": True, "clicks_only": False,
               "min_move_ms": 10, "minimize_on_button": True, "beep": True,
               "show_moves": True, "geometry": "", "hotkeys": DEFAULT_HOTKEYS, "lib_order": [],
               "folders": {}, "lang": "en", "theme": "auto", "colorblind": False,
               "disk_layout": False,          # True depois da 1ª organização dos arquivos: o disco passa a valer
               "trash_remind": True, "trash_reminded": 0.0,
               "timer": {}}                   # cronômetros: condição, tempos, caixas e posição das janelas   # lembrete de esvaziar macros\\trash


def load_config():
    cfg = copy.deepcopy(DEFAULT_CFG)
    path = CONFIG_PATH
    if not os.path.isfile(path) and os.path.isfile(os.path.join(DATA_ROOT, "config.json")):
        path = os.path.join(DATA_ROOT, "config.json")                     # lugar antigo (antes de data\)
    try:
        with open(path, encoding="utf-8") as f:
            d = json.load(f)
        if isinstance(d, dict):
            for k in DEFAULT_CFG:
                if k in d and type(d[k]) is type(DEFAULT_CFG[k]):
                    cfg[k] = d[k]
    except FileNotFoundError:
        pass
    except Exception:
        log_exception("config.json")
    slots = {}
    for k, v in cfg["slots"].items():
        if str(k).isdigit() and 1 <= int(k) <= 12 and isinstance(v, str):
            slots[str(int(k))] = v
    cfg["slots"] = slots
    cfg["lib_order"] = [v for v in cfg["lib_order"] if isinstance(v, str)]
    folders = {}
    for k, v in cfg["folders"].items():
        if is_folder(k) and isinstance(v, dict):
            folders[k] = {"name": str(v.get("name") or "Pasta")[:80], "open": bool(v.get("open", True)),
                          "items": [x for x in v.get("items", []) if isinstance(x, str)]}
    cfg["folders"] = folders
    if cfg["lang"] not in LANGS:
        cfg["lang"] = "en"
    if cfg.get("theme") not in ("auto", "light", "dark"):
        cfg["theme"] = "auto"
    try:
        cfg["hotkeys"] = validate_hotkeys(cfg["hotkeys"])
    except ValueError:
        cfg["hotkeys"] = validate_hotkeys(DEFAULT_HOTKEYS)
    return cfg


def save_config(cfg):
    try:
        os.makedirs(os.path.dirname(CONFIG_PATH), exist_ok=True)
        write_atomic(CONFIG_PATH, json.dumps(cfg, ensure_ascii=False, indent=2))
    except Exception:
        log_exception("salvar config.json")


# ---------------------------------------------------------------------------
# Gravação
# ---------------------------------------------------------------------------
class Recording:
    def __init__(self, clicks_only=False, min_move_ms=10):
        self.t0 = time.perf_counter()
        self.events = []
        self.down_keys = set()
        self.down_buttons = set()
        self.clicks_only = clicks_only
        self.min_move = max(0, min_move_ms) / 1000.0
        self.start_pos = get_cursor_pos()
        self.start_cam = cursor_hidden()
        self.raw_ok = False          # True quando o Raw Input está ativo
        self.pending_dx = 0          # deslocamento cru que ainda não tem passo
        self.pending_dy = 0
        self.cam_fn = cursor_hidden  # trocável nos testes
        self.strip_mod_vks = set()   # definido pelo atalho que encerrou a gravação

    def add_raw(self, dx, dy):
        """Deslocamento cru do mouse (Raw Input). Soma no último movimento gravado:
        o gancho do Windows avisa do movimento antes do Raw Input."""
        if self.clicks_only or not (dx or dy):
            return
        last = self.events[-1] if self.events else None
        if last and last["type"] == "move":
            last["dx"] += dx
            last["dy"] += dy
        else:
            self.pending_dx += dx
            self.pending_dy += dy

    def add_mouse(self, msg, ms):
        t = time.perf_counter()
        x, y = ms.pt.x, ms.pt.y
        cam = self.cam_fn()
        if msg == WM_MOUSEMOVE:
            if self.clicks_only:
                return
            last = self.events[-1] if self.events else None
            if (last and last["type"] == "move" and t - last["t"] < self.min_move
                    and last.get("cam", False) == cam):
                last["x"], last["y"] = x, y
                return
            ev = {"t": t, "type": "move", "x": x, "y": y,
                  "dx": self.pending_dx, "dy": self.pending_dy}
            self.pending_dx = self.pending_dy = 0
            if cam:
                ev["cam"] = True
            self.events.append(ev)
        elif msg in BUTTON_MSGS:
            button, is_down = BUTTON_MSGS[msg]
            if button == "x":
                button = "x1" if (ms.mouseData >> 16) & 0xFFFF == 1 else "x2"
            if is_down:
                self.down_buttons.add(button)
            else:
                if button not in self.down_buttons:
                    return  # soltou um botão apertado antes de começar a gravar
                self.down_buttons.discard(button)
            ev = {"t": t, "type": "mouse_down" if is_down else "mouse_up",
                  "button": button, "x": x, "y": y}
            if cam:
                ev["cam"] = True
            self.events.append(ev)
        elif msg in (WM_MOUSEWHEEL, WM_MOUSEHWHEEL):
            delta = ctypes.c_short((ms.mouseData >> 16) & 0xFFFF).value
            ev = {"t": t, "type": "wheel", "delta": delta,
                  "horizontal": msg == WM_MOUSEHWHEEL, "x": x, "y": y}
            if cam:
                ev["cam"] = True
            self.events.append(ev)

    def add_key(self, down, kb):
        t = time.perf_counter()
        vk = kb.vkCode
        if down:
            self.down_keys.add(vk)
        else:
            if vk not in self.down_keys:
                return  # ex.: soltar a tecla do atalho que iniciou a gravação
            self.down_keys.discard(vk)
        self.events.append({"t": t, "type": "key_down" if down else "key_up", "vk": vk,
                            "scan": kb.scanCode & 0xFFFF, "ext": bool(kb.flags & LLKHF_EXTENDED)})

    def finish(self, strip_last_click=False):
        """Converte os eventos em passos com espera (ms) antes de cada um."""
        evs = list(self.events)
        # modificador ainda apertado que faz parte do atalho de salvar/descartar (ex.: Ctrl de Ctrl+S): remove
        for vk in list(self.down_keys):
            if vk in self.strip_mod_vks:
                for i in range(len(evs) - 1, -1, -1):
                    if evs[i]["type"] == "key_down" and evs[i]["vk"] == vk:
                        del evs[i]
                        break
        # parou pelo botão do app: remove o clique nesse botão
        if strip_last_click:
            for i in range(len(evs) - 1, -1, -1):
                if evs[i]["type"] == "mouse_down" and evs[i]["button"] == "left":
                    evs = evs[:i]
                    break
        steps = []
        if not self.clicks_only and evs:
            x, y = self.start_pos
            st = {"wait": 0, "type": "move", "x": x, "y": y}
            if self.raw_ok:
                st.update(dx=0, dy=0)
            if self.start_cam:
                st["cam"] = True
            steps.append(st)
        prev = self.t0
        for ev in evs:
            wait = max(0, int(round((ev["t"] - prev) * 1000)))
            prev = ev["t"]
            st = {"wait": wait}
            st.update({k: v for k, v in ev.items() if k != "t"})
            if st["type"] == "move" and not self.raw_ok:
                st.pop("dx", None)  # sem Raw Input: a reprodução calcula pela posição
                st.pop("dy", None)
            steps.append(st)
        return steps


# ---------------------------------------------------------------------------
# Ganchos globais de teclado e mouse (thread própria com loop de mensagens)
# ---------------------------------------------------------------------------
class InputHooks:
    def __init__(self, out_queue):
        self.q = out_queue
        self.lock = threading.Lock()
        self.mode = "idle"            # idle | recording | playing
        self.rec = None
        self.play_stop_event = None
        self.hotkeys_enabled = True   # atalho de gravar e F1–F12 quando parado
        self.hotkeys = validate_hotkeys(DEFAULT_HOTKEYS)  # gravar / salvar / descartar
        self._swallowed = set()       # teclas cujo "soltar" também deve ser bloqueado
        self.app_in_front = app_window_in_front
        self.paused = 0               # >0 enquanto há uma janela de diálogo aberta
        self.pick_mode = False        # janela "Comparar imagem" aberta: o atalho de Gravar pega um pixel
        self.slots_assigned = set()   # VKs de F1..F12 com macro
        self.rec_factory = Recording
        self.thread = None
        self.tid = None
        self.error = None
        self.ready = threading.Event()
        self._kb_proc = HOOKPROC(self._kb_cb)
        self._ms_proc = HOOKPROC(self._ms_cb)
        self._wnd_proc = WNDPROC(self._wnd_cb)
        self.raw_ok = False           # Raw Input registrado (movimento de câmera em jogos)
        self._raw_buf = ctypes.create_string_buffer(256)

    # -- transições de estado (chamadas de qualquer thread)
    def try_begin_recording(self, rec):
        with self.lock:
            if self.mode != "idle":
                return False
            rec.raw_ok = self.raw_ok
            self.rec, self.mode = rec, "recording"
            return True

    def end_recording(self):
        with self.lock:
            if self.mode != "recording":
                return None
            rec, self.rec, self.mode = self.rec, None, "idle"
            return rec

    def try_begin_playing(self, stop_event):
        with self.lock:
            if self.mode != "idle":
                return False
            self.play_stop_event, self.mode = stop_event, "playing"
            return True

    def end_playing(self):
        with self.lock:
            if self.mode == "playing":
                self.mode, self.play_stop_event = "idle", None

    # -- thread
    def start(self):
        self.thread = threading.Thread(target=self._run, name="hooks", daemon=True)
        self.thread.start()
        self.ready.wait(5)
        return self.error is None and self.ready.is_set()

    def stop(self):
        if self.tid:
            user32.PostThreadMessageW(self.tid, WM_QUIT, 0, 0)
        if self.thread:
            self.thread.join(2)

    def _run(self):
        self.tid = kernel32.GetCurrentThreadId()
        hmod = kernel32.GetModuleHandleW(None)
        hk = user32.SetWindowsHookExW(WH_KEYBOARD_LL, self._kb_proc, hmod, 0)
        hm = user32.SetWindowsHookExW(WH_MOUSE_LL, self._ms_proc, hmod, 0)
        if not hk or not hm:
            self.error = f"SetWindowsHookEx falhou (erro {ctypes.get_last_error()})"
            for h in (hk, hm):
                if h:
                    user32.UnhookWindowsHookEx(h)
            self.ready.set()
            return
        hwnd = None
        try:
            hwnd = self._setup_raw_input(hmod)
        except Exception:
            log_exception("Raw Input")
        self.ready.set()
        msg = wintypes.MSG()
        while user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
            if msg.hWnd:
                user32.DispatchMessageW(ctypes.byref(msg))
        user32.UnhookWindowsHookEx(hk)
        user32.UnhookWindowsHookEx(hm)
        if hwnd:
            user32.DestroyWindow(hwnd)

    def _setup_raw_input(self, hmod):
        """Janela invisível que recebe o deslocamento cru do mouse mesmo em segundo plano."""
        wc = WNDCLASSW()
        wc.lpfnWndProc = self._wnd_proc
        wc.hInstance = hmod
        wc.lpszClassName = "GravadorMacrosRawInput"
        user32.RegisterClassW(ctypes.byref(wc))
        hwnd = user32.CreateWindowExW(0, wc.lpszClassName, "", 0, 0, 0, 0, 0,
                                      HWND_MESSAGE, None, hmod, None)
        if not hwnd:
            return None
        rid = RAWINPUTDEVICE(0x01, 0x02, RIDEV_INPUTSINK, hwnd)  # página genérica, mouse
        self.raw_ok = bool(user32.RegisterRawInputDevices(ctypes.byref(rid), 1, ctypes.sizeof(rid)))
        return hwnd

    def _wnd_cb(self, hwnd, msg, w_param, l_param):
        if msg == WM_INPUT:
            try:
                rec = self.rec
                if self.mode == "recording" and rec is not None:
                    d = self._read_raw(l_param)
                    if d:
                        rec.add_raw(*d)
            except Exception:
                log_exception("Raw Input")
        return user32.DefWindowProcW(hwnd, msg, w_param, l_param)

    def _read_raw(self, l_param):
        size = wintypes.UINT(ctypes.sizeof(self._raw_buf))
        n = user32.GetRawInputData(l_param, RID_INPUT, self._raw_buf, ctypes.byref(size),
                                   ctypes.sizeof(RAWINPUTHEADER))
        if n == 0xFFFFFFFF or n < ctypes.sizeof(RAWINPUT_MOUSE):
            return None
        ri = RAWINPUT_MOUSE.from_buffer(self._raw_buf)
        if ri.header.dwType != RIM_TYPEMOUSE or not ri.header.hDevice:
            return None  # hDevice vazio = movimento simulado por programa
        if ri.mouse.usFlags & MOUSE_MOVE_ABSOLUTE:
            return None  # mesa digitalizadora / área de trabalho remota: sem deslocamento
        return ri.mouse.lLastX, ri.mouse.lLastY

    @staticmethod
    def _mods():
        g = user32.GetAsyncKeyState
        return (bool(g(0x11) & 0x8000), bool(g(0x10) & 0x8000),
                bool(g(0x12) & 0x8000), bool((g(0x5B) | g(0x5C)) & 0x8000))

    def _kb_cb(self, n_code, w_param, l_param):
        try:
            if n_code == 0:
                kb = ctypes.cast(l_param, ctypes.POINTER(KBDLLHOOKSTRUCT)).contents
                if self.handle_key(w_param, kb):
                    return 1
        except Exception:
            log_exception("gancho de teclado")
        return user32.CallNextHookEx(None, n_code, w_param, l_param)

    def _ms_cb(self, n_code, w_param, l_param):
        try:
            if n_code == 0 and self.mode == "recording":
                rec = self.rec
                ms = ctypes.cast(l_param, ctypes.POINTER(MSLLHOOKSTRUCT)).contents
                if rec is not None and not (ms.flags & LLMHF_INJECTED):
                    rec.add_mouse(w_param, ms)
        except Exception:
            log_exception("gancho de mouse")
        return user32.CallNextHookEx(None, n_code, w_param, l_param)

    def _timer_key(self, vk, ext, mods, down):
        """Cronômetros (parado ou reproduzindo; na gravação não, a tecla vai para a macro)."""
        for action in ("timer", "timer_prog"):
            hk = self.hotkeys.get(action)
            if hk and hotkey_matches(hk, vk, ext, mods):
                if down:
                    self._swallowed.add(vk)
                    self.q.put(("timer", action))
                return True
        return False

    def handle_key(self, w_param, kb):
        """Retorna True para bloquear a tecla (não chega aos outros programas)."""
        if kb.flags & LLKHF_INJECTED:
            return False  # teclas enviadas pela própria reprodução
        vk = kb.vkCode
        down = w_param in (WM_KEYDOWN, WM_SYSKEYDOWN)
        mode = self.mode

        if mode == "playing":
            if vk in self._swallowed and not down:
                self._swallowed.discard(vk)
                return True
            if hotkey_matches(self.hotkeys["stop"], vk, bool(kb.flags & LLKHF_EXTENDED), self._mods(),
                              extra_mods_ok=True):
                ev = self.play_stop_event
                if down and ev is not None:
                    self._swallowed.add(vk)  # o "soltar" também não chega ao programa
                    ev.set()
                    self.q.put(("stop_play",))
                return True
            if VK_F1 <= vk <= VK_F12 and vk in self.slots_assigned and not any(self._mods()):
                return True  # evita disparar de novo sem querer
            return self._timer_key(vk, bool(kb.flags & LLKHF_EXTENDED), self._mods(), down)

        # soltar uma tecla cujo "apertar" foi bloqueado (ex.: o E do Ctrl+E que salvou): bloqueia também
        if not down and vk in self._swallowed:
            self._swallowed.discard(vk)
            return True

        mods = self._mods()
        ctrl, shift, alt, win = mods
        ext = bool(kb.flags & LLKHF_EXTENDED)
        hk = self.hotkeys

        if mode == "recording":
            for action in ("save", "discard", "record"):
                if hotkey_matches(hk[action], vk, ext, mods):
                    if down:
                        self._swallowed.add(vk)
                        if action != "record":
                            rec = self.end_recording()
                            if rec is not None:
                                rec.strip_mod_vks = set().union(*(MOD_VKS[m] for m, _ in MOD_NAMES
                                                                  if hk[action].get(m)))
                                self.q.put(("rec_save" if action == "save" else "rec_discard", rec))
                    return True
            rec = self.rec
            if rec is not None:
                rec.add_key(down, kb)
            return False

        # parado
        if self.pick_mode:   # janela "Comparar imagem": Gravar = pega pixel, Salvar = salva e fecha, Descartar = cancela
            for action, msg in (("record", "pick_pixel"), ("save", "pick_save"), ("discard", "pick_cancel")):
                if hotkey_matches(hk[action], vk, ext, mods):
                    if down:
                        self._swallowed.add(vk)
                        self.q.put((msg,))
                    return True
        if self.paused or not self.hotkeys_enabled:
            return False
        if self._timer_key(vk, ext, mods, down):
            return True
        if hotkey_matches(hk["record"], vk, ext, mods):
            if self.app_in_front():
                return False  # na janela do app quem trata é a própria janela (não atrapalha digitar)
            if down:
                self._swallowed.add(vk)
                rec = self.rec_factory()
                if self.try_begin_recording(rec):
                    self.q.put(("rec_started",))
            return True
        if VK_F1 <= vk <= VK_F12 and vk in self.slots_assigned and not (ctrl or shift or alt or win):
            if down:
                self.q.put(("play_slot", vk - VK_F1 + 1))
            return True
        return False


# ---------------------------------------------------------------------------
# Reprodução
# ---------------------------------------------------------------------------
class Player(threading.Thread):
    def __init__(self, macro, out_queue, extra_start_ms=0, output=None):
        super().__init__(name="player", daemon=True)
        self.steps = copy.deepcopy(macro["steps"])
        self.repeat = int(macro.get("repeat", 1))
        self.repeat_wait = int(macro.get("repeat_wait_ms", 0)) / 1000.0
        self.start_wait = (int(macro.get("start_wait_ms", 0)) + extra_start_ms) / 1000.0
        self.q = out_queue
        self.out = output or WinOutput()
        self.mouse_mode = macro.get("mouse_mode", "auto")
        self.last_xy = None
        self.stop_event = threading.Event()
        self.held_keys = {}
        self.held_buttons = set()
        self.runs_done = 0
        self.pairs, _ = block_pairs(self.steps)
        self.elses = else_map(self.steps)                                  # Se -> Senão
        self.else_end = {e: self.pairs[i] for i, e in self.elses.items() if i in self.pairs}  # Senão -> fim
        self.read_colors = screen_colors   # trocável nos testes
        self.ocr = OCR.read_region         # idem (texto na tela)
        self.grab = grab_region            # idem (ícones e barra)
        self.vars = {}                     # variáveis da macro (nome em minúsculas -> texto)
        self._last_jump = 0.0
        if uses_ocr(self.steps):
            OCR.warm_up()                  # abre o OCR enquanto a macro começa

    def _wait_until(self, deadline):
        while True:
            if self.stop_event.is_set():
                return False
            rem = deadline - time.perf_counter()
            if rem <= 0:
                return True
            time.sleep(min(rem, 0.05))

    def run(self):
        period = False
        try:
            period = winmm.timeBeginPeriod(1) == 0
        except Exception:
            pass
        try:
            if not self.steps:
                return
            self.vars = {}                 # zeram a cada reprodução (continuam entre as repetições)
            self._post_vars()
            if not self._wait_until(time.perf_counter() + self.start_wait):
                return
            n = 0
            while self.repeat == 0 or n < self.repeat:
                n += 1
                self.q.put(("play_progress", n, self.repeat))
                if not self._run_once():
                    return
                self.runs_done = n
                if self.repeat != 0 and n >= self.repeat:
                    break
                if not self._wait_until(time.perf_counter() + self.repeat_wait):
                    return
        except Exception as e:
            log_exception("reprodução")
            self.q.put(("play_error", str(e)))
        finally:
            self._release_all()
            if period:
                winmm.timeEndPeriod(1)
            self.q.put(("play_done", self.stop_event.is_set(), self.runs_done))

    def _run_once(self):
        """Uma execução da macro, com blocos (Se/Enquanto/Repetir) e "Ir para". False = interrompida."""
        steps, pairs = self.steps, self.pairs
        t = time.perf_counter()
        self._last_jump = t
        pc, from_loop, counters = 0, False, {}
        while pc < len(steps):
            st = steps[pc]
            t += st["wait"] / 1000.0
            if not self._wait_until(t):
                return False
            typ = st["type"]
            if typ in BLOCK_TYPES:
                end = pairs[pc]
                enter = True
                if typ == "when":
                    enter = self._wait_cond(st)
                    if enter is None:
                        return False
                    t = max(t, time.perf_counter())     # o tempo esperado conta: o resto segue daqui
                elif typ in COND_BLOCKS:
                    enter = self._eval(st["cond"])
                    t = max(t, time.perf_counter())     # leitura lenta (OCR) não "comprime" os passos seguintes
                elif typ == "for":
                    if not from_loop:
                        counters[pc] = 0
                    cnt = counters.get(pc, 0)
                    enter = st["count"] == 0 or cnt < st["count"]
                    counters[pc] = cnt + 1 if enter else 0
                from_loop = False
                if enter:
                    pc += 1
                elif pc in self.elses:     # Se falso com Senão: roda o que está depois do Senão
                    pc = self.elses[pc] + 1
                else:
                    pc = end + 1
            elif typ == "end":
                start = pairs[pc]
                if steps[start]["type"] in ("while", "for"):
                    pc, from_loop = start, True     # volta ao início para checar de novo
                    t = self._loop_tick(t)
                else:
                    pc += 1
            elif typ == "else":            # chegou ao Senão vindo da parte "verdadeira": pula para o fim
                pc = self.else_end.get(pc, pc) + 1
            elif typ in VAR_STEPS:
                self._exec_var(st)
                if typ == "read_var":
                    t = max(t, time.perf_counter())
                pc += 1
            elif typ == "goto":
                if not 1 <= st["target"] <= len(steps):
                    raise ValueError(tr("o passo #{v0} manda ir para o #{v1}, que não existe (a macro tem {v2} passos).", v0=pc + 1, v1=st['target'], v2=len(steps)))
                pc, from_loop = st["target"] - 1, False
                t = self._loop_tick(t)
            else:
                self._exec(st)
                pc += 1
        return True

    def _eval(self, cond):
        return eval_cond(cond, self.read_colors, self.vars, self.ocr)[0]

    def _wait_cond(self, st):
        """Bloco Quando: checa a condição a cada "every" ms até dar verdadeiro (True) ou passar o
        "limit" (False; a última checagem é no limite). None = interrompido."""
        every, limit = st["every"] / 1000.0, st["limit"] / 1000.0
        t0 = time.perf_counter()
        nxt = t0
        while True:
            if self.stop_event.is_set():
                return None
            if self._eval(st["cond"]):
                return True
            now = time.perf_counter()
            if now - t0 >= limit:
                return False
            nxt = max(nxt + every, now)       # leitura demorada: checa de novo logo em seguida
            nxt = min(nxt, t0 + limit)
            if not self._wait_until(nxt):
                return None

    def _post_vars(self):
        q = getattr(self, "q", None)
        if q is not None:
            q.put(("vars", dict(self.vars)))   # janela Variáveis (ao vivo)

    def _exec_var(self, st):
        try:
            self._exec_var_inner(st)
        finally:
            self._post_vars()

    def _exec_var_inner(self, st):
        key = var_key(st["name"])
        if st["type"] == "set_var":
            self.vars[key] = st["value"]
        elif st["type"] == "add_var":
            cur = to_number(self.vars.get(key, ""), first=True) or 0.0
            self.vars[key] = format_number(cur + st["amount"])
        else:
            r, mode = st["region"], st.get("mode", "text")
            got = None
            if r["w"] > 0 and r["h"] > 0:
                if mode in ("icons", "bar"):
                    look = st.get("look") or {}
                    g = self.grab(r) if look.get("full") else None
                    got = read_image_value(mode, *g, look) if g else None
                else:
                    kw = {"profile": st["profile"]} if st.get("profile") else {}
                    if mode == "digits":
                        kw["digits"] = True
                    got = self.ocr(r, **kw)
                    if got is not None and (st.get("pick") or st.get("roman")):
                        got = pick_text(got, st.get("pick", ""), st.get("roman", False))
            self.vars[key] = " ".join((got or "").split())

    def _loop_tick(self, t):
        """Em cada volta de laço: no mínimo 1 ms por volta (um laço sem espera não trava o PC
        e o Interromper continua funcionando) e não tenta "recuperar" atraso grande."""
        now = time.perf_counter()
        if t < now - 0.05:
            t = now
        if t - self._last_jump < 0.001:
            t = self._last_jump + 0.001
        self._last_jump = t
        return t

    def _relative(self, st):
        if self.mouse_mode == "rel":
            return True
        return self.mouse_mode == "auto" and bool(st.get("cam"))

    def _exec(self, st):
        t = st["type"]
        rel = t in MOUSE_TYPES and self._relative(st)
        if t == "move":
            if rel:
                dx, dy = st.get("dx"), st.get("dy")
                if dx is None or dy is None:  # passo sem deslocamento gravado
                    px, py = self.last_xy or (st["x"], st["y"])
                    dx, dy = st["x"] - px, st["y"] - py
                if dx or dy:
                    self.out.move_rel(dx, dy)
            else:
                self.out.set_cursor(st["x"], st["y"])
            self.last_xy = (st["x"], st["y"])
        elif t in ("mouse_down", "mouse_up"):
            if not rel:  # na câmera, clicar onde a mira estiver
                self.out.set_cursor(st["x"], st["y"])
            up = t == "mouse_up"
            self.out.button(st["button"], up)
            if up:
                self.held_buttons.discard(st["button"])
            else:
                self.held_buttons.add(st["button"])
        elif t == "wheel":
            if not rel:
                self.out.set_cursor(st["x"], st["y"])
            self.out.wheel(st["delta"], st["horizontal"])
        elif t in KEY_TYPES:
            up = t == "key_up"
            self.out.key(st["vk"], st["scan"], st["ext"], up)
            if up:
                self.held_keys.pop(st["vk"], None)
            else:
                self.held_keys[st["vk"]] = (st["scan"], st["ext"])

    def _release_all(self):
        """Ao terminar ou parar, solta o que a macro deixou apertado."""
        try:
            for vk, (scan, ext) in list(self.held_keys.items()):
                self.out.key(vk, scan, ext, True)
            for b in list(self.held_buttons):
                self.out.button(b, True)
        except Exception:
            log_exception("soltar teclas")
        self.held_keys.clear()
        self.held_buttons.clear()


SOUNDS_DIR = os.path.join(BASE_DIR, "sounds")
SOUND_FILES = {"start": "Record.wav", "save": "Save.wav", "discard": "Trash.wav", "done": "Done.wav",
               "stop": "Stop.wav"}


def beep(kind, enabled=True):
    """Toca o som (arquivo .wav da pasta sounds) sem travar a interface."""
    if not enabled or winsound is None:
        return
    name = SOUND_FILES.get(kind)
    if not name:
        return
    path = os.path.join(SOUNDS_DIR, name)
    if not os.path.isfile(path):
        return
    try:
        winsound.PlaySound(path, winsound.SND_FILENAME | winsound.SND_ASYNC | winsound.SND_NODEFAULT)
    except Exception:
        log_exception("tocar som " + name)


# ---------------------------------------------------------------------------
# Diálogos
# ---------------------------------------------------------------------------
# ---------------------------------------------------------------------------
# Visual: "cartão de instruções de fliperama" — #2E529E nas faixas e teclas, vermelho só para GRAVANDO
# e erros, cantos retos. Claro ou escuro conforme o Windows (lido ao abrir o app).
# ---------------------------------------------------------------------------
THEME_LIGHT = {
    "bg": "#EEF1F6", "panel": "#FFFFFF", "field": "#FFFFFF", "ink": "#10131A", "ink2": "#2B3240", "muted": "#5B6474",
    "line": "#C3CBD8", "primary": "#2E529E", "primary_hi": "#3A62B4", "primary_lo": "#244381", "on_primary": "#FFFFFF",
    "head": "#E3E9F4", "head_ink": "#1C2B4A", "hover": "#E6ECF6", "press": "#D3DDEF", "disabled": "#8A93A3",
    "rec": "#C62828", "play": "#1C3770", "warn": "#4A5262", "link": "#2E529E",
    "ok_bg": "#DDF1E1", "ok_ink": "#1B5E20", "bad_bg": "#F8DCDD", "bad_ink": "#8A1C1C", "info_bg": "#E3E9F4",
    "info_ink": "#1C2B4A", "chip_bg": "#E6E9EF",
    "row_mouse": "#EAF0FA", "row_wheel": "#E2E9F6", "row_key": "#F3F6FB", "row_wait": "#EEF0F3", "row_block": "#DAE3F3",
    "row_else": "#FFEFD6", "else_ink": "#7A4A00", "row_end": "#F3F5F9", "end_ink": "#5F6980", "row_goto": "#C9D5EC",
    "row_var": "#E6ECF8", "move_ink": "#5F6980", "drop": "#CBD9F1", "empty": "#646D80", "pick": "#FFE58A",
}
THEME_DARK = {
    "bg": "#14171D", "panel": "#1B1F27", "field": "#10131A", "ink": "#E6EAF1", "ink2": "#C9D0DC", "muted": "#9AA4B5",
    "line": "#333A48", "primary": "#2E529E", "primary_hi": "#3A62B4", "primary_lo": "#244381", "on_primary": "#FFFFFF",
    "head": "#222A39", "head_ink": "#C9D3E6", "hover": "#252C39", "press": "#2E3748", "disabled": "#6A7385",
    "rec": "#C62828", "play": "#1C3770", "warn": "#3A4150", "link": "#8FB0F0",
    "ok_bg": "#1C3324", "ok_ink": "#9BE2AC", "bad_bg": "#3A1F22", "bad_ink": "#FFA4A4", "info_bg": "#222A39",
    "info_ink": "#C9D3E6", "chip_bg": "#262B35",
    "row_mouse": "#1C273A", "row_wheel": "#202D45", "row_key": "#1A2232", "row_wait": "#20242C", "row_block": "#26324D",
    "row_else": "#35291A", "else_ink": "#F0C27A", "row_end": "#1D2129", "end_ink": "#A0A9BA", "row_goto": "#2F3F63",
    "row_var": "#1E2A40", "move_ink": "#A0A9BA", "drop": "#2C3E63", "empty": "#8A93A6", "pick": "#5A4A12",
}
PAL = dict(THEME_LIGHT, dark=False)      # vale a clara até o app abrir (testes, janelas avulsas)
BAND_FONT = None


def windows_uses_dark():
    """True se o Windows está no modo escuro para apps (Configurações > Personalização > Cores)."""
    try:
        import winreg
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER,
                            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize") as k:
            return winreg.QueryValueEx(k, "AppsUseLightTheme")[0] == 0
    except OSError:
        return False


def _font_family(root, *names):
    fam = set(tkfont.families(root))
    return next((n for n in names if n in fam), "Segoe UI")


_DARK_DONE = set()


def dark_titlebar(win):
    """Barra de título escura do Windows 10/11 quando o tema é escuro. Uma vez por janela."""
    if not PAL.get("dark"):
        return
    try:
        hwnd = user32.GetParent(win.winfo_id()) or win.winfo_id()
        if hwnd in _DARK_DONE:
            return
        _DARK_DONE.add(hwnd)
        val = ctypes.c_int(1)
        for attr in (20, 19):          # DWMWA_USE_IMMERSIVE_DARK_MODE (novo / antigo)
            if ctypes.windll.dwmapi.DwmSetWindowAttribute(wintypes.HWND(hwnd), attr, ctypes.byref(val), 4) == 0:
                break
        win.after(30, lambda: _nudge(win))
    except (AttributeError, OSError, tk.TclError):
        pass


def _nudge(win):
    """Muda o tamanho 1 px e volta: o Windows redesenha a barra de título já escura."""
    try:
        if not win.winfo_exists() or not win.winfo_ismapped():
            return
        w, h = win.winfo_width(), win.winfo_height()
        win.geometry(f"{w + 1}x{h}")
        win.update_idletasks()
        fixed = win.master is None or getattr(win, "fixed_size", False)   # janela principal e Tutorial
        win.geometry(f"{w}x{h}" if fixed else "")                          # diálogos voltam ao tamanho automático
    except tk.TclError:
        pass


# Modo daltônico: as cores que carregam significado vêm do conjunto universal de cores da CUD (Color
# Universal Design; CUDO / "Guidebook" 2ª ed., 2018, cores de tela ver.4), feito para ser distinguível em
# todos os tipos de daltonismo (protan, deutan, tritan) e baixa visão. O azul principal #2E529E continua.
CUD = {"red": "#FF4B00", "yellow": "#FFF100", "green": "#03AF7A", "blue": "#005AFF", "sky": "#4DC4FF",
       "pink": "#FF8082", "orange": "#F6AA00", "purple": "#990099", "brown": "#804000",
       "light_pink": "#FFCABF", "cream": "#FFFF80", "light_yg": "#D8F255", "light_sky": "#BFE4FF",
       "beige": "#FFCA80", "light_green": "#77D9A8", "light_purple": "#C9ACE6",
       "white": "#FFFFFF", "light_gray": "#C8C8CB", "gray": "#84919E", "black": "#000000"}
GROUP_HUES_CB = (CUD["blue"], CUD["orange"], CUD["sky"], CUD["purple"])
THEME_CB_LIGHT = {
    "rec": CUD["red"], "on_rec": "#000000",
    "ok_bg": CUD["light_green"], "ok_ink": "#10131A", "bad_bg": CUD["light_pink"], "bad_ink": "#10131A",
    "row_else": CUD["cream"], "else_ink": CUD["brown"], "pick": CUD["yellow"],
    "cb_hit": CUD["blue"], "cb_miss": CUD["brown"], "end_ink": "#5A6372", "move_ink": "#5A6372",
}
THEME_CB_DARK = {
    "rec": CUD["red"], "on_rec": "#000000",
    "ok_bg": "#173D30", "ok_ink": CUD["light_green"], "bad_bg": "#4A2A23", "bad_ink": CUD["light_pink"],
    "row_else": "#3D3A12", "else_ink": CUD["cream"], "pick": "#5A5400",
    "cb_hit": CUD["sky"], "cb_miss": CUD["pink"], "end_ink": "#B4BCCB", "move_ink": "#B4BCCB",
}


def apply_theme(root, dark=None, colorblind=False):
    """Aplica a paleta (clara/escura; modo daltônico por cima) a todos os controles ttk e às janelas Tk
    criadas depois."""
    global BAND_FONT
    dark = windows_uses_dark() if dark is None else dark
    PAL.clear()
    PAL.update(THEME_DARK if dark else THEME_LIGHT)
    PAL["on_rec"] = "#FFFFFF"
    if colorblind:
        PAL.update(THEME_CB_DARK if dark else THEME_CB_LIGHT)
        PAL["ok_ink_tree"], PAL["bad_ink_tree"] = PAL["cb_hit"], PAL["cb_miss"]
    PAL["dark"] = dark
    PAL["cb"] = bool(colorblind)
    p = PAL
    s = ttk.Style(root)
    s.theme_use("clam")
    base = tkfont.nametofont("TkDefaultFont")
    bold = (base.actual("family"), base.actual("size"), "bold")
    BAND_FONT = tkfont.Font(root, family=_font_family(root, "Bahnschrift SemiBold Condensed", "Bahnschrift SemiBold",
                                                       "Segoe UI Semibold"), size=11)
    s.configure(".", background=p["bg"], foreground=p["ink"], fieldbackground=p["field"], bordercolor=p["line"],
                lightcolor=p["bg"], darkcolor=p["bg"], troughcolor=p["bg"], focuscolor=p["primary"],
                selectbackground=p["primary"], selectforeground=p["on_primary"], insertcolor=p["ink"],
                arrowcolor=p["ink2"], relief="flat")
    s.map(".", foreground=[("disabled", p["disabled"])])
    s.configure("TFrame", background=p["bg"])
    s.configure("TLabel", background=p["bg"], foreground=p["ink"])
    btn = dict(background=p["panel"], foreground=p["ink"], bordercolor=p["line"], lightcolor=p["panel"],
               darkcolor=p["panel"], padding=(7, 3), relief="flat", focuscolor=p["primary"], focusthickness=1)
    s.configure("TButton", **btn)
    state_bg = [("disabled", p["bg"]), ("pressed", p["press"]), ("active", p["hover"])]
    s.map("TButton", background=state_bg, lightcolor=state_bg, darkcolor=state_bg,
          bordercolor=[("disabled", p["line"]), ("pressed", p["primary"]), ("active", p["primary"])],
          foreground=[("disabled", p["disabled"])])
    s.configure("Primary.TButton", background=p["primary"], foreground=p["on_primary"], bordercolor=p["primary"],
                lightcolor=p["primary"], darkcolor=p["primary"])
    prim = [("disabled", p["line"]), ("pressed", p["primary_lo"]), ("active", p["primary_hi"])]
    s.map("Primary.TButton", background=prim, lightcolor=prim, darkcolor=prim, bordercolor=prim,
          foreground=[("disabled", p["disabled"])])
    for w in ("TCheckbutton", "TRadiobutton"):
        s.configure(w, background=p["bg"], foreground=p["ink"], indicatorbackground=p["field"],
                    indicatorforeground=p["primary"], upperbordercolor=p["line"], lowerbordercolor=p["line"],
                    focuscolor=p["primary"])
        s.map(w, background=[("active", p["bg"])], indicatorbackground=[("pressed", p["press"]), ("active", p["hover"])])
    field = dict(fieldbackground=p["field"], foreground=p["ink"], bordercolor=p["line"], lightcolor=p["field"],
                 darkcolor=p["field"], padding=3, insertcolor=p["ink"])
    for w in ("TEntry", "TSpinbox", "TCombobox"):
        s.configure(w, **field)
        s.map(w, bordercolor=[("focus", p["primary"])], lightcolor=[("focus", p["primary"])],
              fieldbackground=[("readonly", p["field"]), ("disabled", p["bg"])],
              foreground=[("disabled", p["disabled"])],
              selectbackground=[("readonly", "!focus", p["field"])], selectforeground=[("readonly", "!focus", p["ink"])])
    s.configure("TSpinbox", arrowsize=11, background=p["panel"])
    s.configure("TCombobox", arrowsize=13, background=p["panel"])
    s.map("TCombobox", background=[("active", p["hover"])], arrowcolor=[("disabled", p["disabled"])])
    s.configure("Treeview", background=p["panel"], fieldbackground=p["panel"], foreground=p["ink"],
                bordercolor=p["line"], lightcolor=p["panel"], darkcolor=p["panel"])
    s.map("Treeview", background=[("selected", p["primary"])], foreground=[("selected", p["on_primary"])])
    s.configure("Treeview.Heading", background=p["head"], foreground=p["head_ink"], bordercolor=p["line"],
                lightcolor=p["head"], darkcolor=p["head"], relief="flat", font=bold, padding=(6, 3))
    s.map("Treeview.Heading", background=[("active", p["hover"])], lightcolor=[("active", p["hover"])],
          darkcolor=[("active", p["hover"])])
    s.configure("TScrollbar", background=p["line"], troughcolor=p["bg"], bordercolor=p["bg"], lightcolor=p["line"],
                darkcolor=p["line"], arrowcolor=p["ink2"], gripcount=0)
    s.map("TScrollbar", background=[("pressed", p["primary"]), ("active", p["muted"])],
          lightcolor=[("pressed", p["primary"]), ("active", p["muted"])],
          darkcolor=[("pressed", p["primary"]), ("active", p["muted"])])
    s.configure("TNotebook", background=p["bg"], bordercolor=p["line"], lightcolor=p["bg"], darkcolor=p["bg"],
                tabmargins=(0, 0, 0, 0))
    s.configure("TNotebook.Tab", background=p["bg"], foreground=p["ink2"], bordercolor=p["line"],
                lightcolor=p["bg"], darkcolor=p["bg"], padding=(14, 5))
    s.map("TNotebook.Tab", background=[("selected", p["primary"]), ("active", p["hover"])],
          foreground=[("selected", p["on_primary"])], lightcolor=[("selected", p["primary"])],
          darkcolor=[("selected", p["primary"])], bordercolor=[("selected", p["primary"])])
    s.configure("TLabelframe", background=p["bg"], bordercolor=p["line"], lightcolor=p["bg"], darkcolor=p["bg"])
    s.configure("TLabelframe.Label", background=p["bg"], foreground=p["link"], font=bold)
    s.configure("TSeparator", background=p["line"])
    s.configure("Slots.Treeview", background=p["bg"], fieldbackground=p["bg"], bordercolor=p["bg"], lightcolor=p["bg"],
                darkcolor=p["bg"], borderwidth=0)
    s.configure("TMenubutton", background=p["field"], foreground=p["ink"], bordercolor=p["line"], lightcolor=p["field"],
                darkcolor=p["field"], arrowcolor=p["ink2"], padding=(6, 3), relief="flat")
    s.map("TMenubutton", background=[("active", p["hover"])], bordercolor=[("focus", p["primary"]), ("active", p["primary"])])
    s.configure("TPanedwindow", background=p["bg"])
    s.configure("Sash", sashthickness=8, gripcount=0, background=p["bg"], lightcolor=p["bg"], darkcolor=p["bg"])
    root.configure(bg=p["bg"])
    for pat, val in (("*Toplevel.background", p["bg"]), ("*Text.background", p["field"]), ("*Text.foreground", p["ink"]),
                     ("*Listbox.background", p["field"]), ("*Listbox.foreground", p["ink"]),
                     ("*Listbox.selectBackground", p["primary"]), ("*Listbox.selectForeground", p["on_primary"]),
                     ("*TCombobox*Listbox.background", p["field"]), ("*TCombobox*Listbox.foreground", p["ink"]),
                     ("*TCombobox*Listbox.selectBackground", p["primary"]),
                     ("*TCombobox*Listbox.selectForeground", p["on_primary"]),
                     ("*Menu.background", p["panel"]), ("*Menu.foreground", p["ink"]),
                     ("*Menu.activeBackground", p["primary"]), ("*Menu.activeForeground", p["on_primary"]),
                     ("*Menu.relief", "flat"), ("*Menu.borderWidth", 1)):
        root.option_add(pat, val)
    root.bind_class("Toplevel", "<Map>", lambda e: dark_titlebar(e.widget) if e.widget.winfo_toplevel() is e.widget
                    else None, add="+")
    return p


# Grupos na lista de passos: cada grupo de 1º nível ganha uma cor (em rodízio) e os subgrupos herdam a cor,
# mais clara a cada nível. Âmbar fica só para o Senão; vermelho só para gravar/erros.
GROUP_HUES = ("#2E529E", "#0F8A7E", "#6D4BC4", "#2F8A4C")


def _mix(a, b, t):
    """Cor a misturada com b (t = quanto de a)."""
    ca = [int(a[i:i + 2], 16) for i in (1, 3, 5)]
    cb = [int(b[i:i + 2], 16) for i in (1, 3, 5)]
    return "#%02X%02X%02X" % tuple(round(x * t + y * (1 - t)) for x, y in zip(ca, cb))


def group_tint(hue, level, header):
    """Fundo da linha de um grupo: hue = índice da cor, level = 1, 2, 3, header = linha de início do bloco."""
    lv = min(max(level, 1), 3) - 1
    if PAL.get("dark"):
        t = (0.46, 0.34, 0.25)[lv] if header else (0.26, 0.18, 0.12)[lv]
    else:
        t = (0.28, 0.20, 0.14)[lv] if header else (0.13, 0.085, 0.05)[lv]
    hues = GROUP_HUES_CB if PAL.get("cb") else GROUP_HUES
    return _mix(hues[hue % len(hues)], PAL["panel"], t)


def step_group_ctx(steps, pairs):
    """Para cada passo: (cor, nível, é_início) do grupo em que ele está, ou None fora de grupo."""
    out, stack, n_top = [], [], 0
    for i, st in enumerate(steps):
        typ = st["type"]
        if typ in BLOCK_TYPES and i in pairs:
            if stack:
                hue = stack[-1][1]
            else:
                hue, n_top = n_top % len(GROUP_HUES), n_top + 1
            stack.append((i, hue))
            out.append((hue, len(stack), True))
        elif typ == "end" and stack and pairs.get(i) == stack[-1][0]:
            out.append((stack[-1][1], len(stack), False))
            stack.pop()
        else:
            out.append((stack[-1][1], len(stack), False) if stack else None)
    return out


def band_panel(parent, title):
    """Painel do cartão: faixa #2E529E com o título em caixa alta condensada e o conteúdo embaixo, com borda fina.
    Devolve (moldura, área de conteúdo)."""
    outer = tk.Frame(parent, bg=PAL["bg"], highlightthickness=1, highlightbackground=PAL["line"],
                     highlightcolor=PAL["line"], bd=0)
    outer.band_label = tk.Label(outer, text=title.strip().upper(), bg=PAL["primary"], fg=PAL["on_primary"], anchor="w",
                                padx=10, pady=4, font=BAND_FONT or ("Segoe UI Semibold", 11))
    outer.band_label.pack(fill="x")
    body = ttk.Frame(outer, padding=8)
    body.pack(fill="both", expand=True)
    return outer, body


# fonte de pixel 3×5 das teclas F1–F12 (o "cartão de fliperama")
_PIX = {"F": ("111", "100", "110", "100", "100"), "0": ("111", "101", "101", "101", "111"),
        "1": ("010", "110", "010", "010", "111"), "2": ("111", "001", "111", "100", "111"),
        "3": ("111", "001", "111", "001", "111"), "4": ("101", "101", "111", "001", "001"),
        "5": ("111", "100", "111", "001", "111"), "6": ("111", "100", "111", "101", "111"),
        "7": ("111", "001", "001", "001", "001"), "8": ("111", "101", "111", "101", "111"),
        "9": ("111", "101", "111", "001", "111")}


def key_block_image(master, text, scale=2, width=34, height=18):
    """Bloco quadrado #2E529E com o texto em pixels brancos (ex.: "F12")."""
    img = tk.PhotoImage(master=master, width=width, height=height)
    img.put(PAL["primary"], to=(0, 0, width, height))
    tw = len(text) * 3 * scale + (len(text) - 1) * scale
    x0, y0 = (width - tw) // 2, (height - 5 * scale) // 2
    for i, ch in enumerate(text):
        rows = _PIX.get(ch)
        if not rows:
            continue
        cx = x0 + i * 4 * scale
        for ry, row in enumerate(rows):
            for rx, bit in enumerate(row):
                if bit == "1":
                    x, y = cx + rx * scale, y0 + ry * scale
                    img.put(PAL["on_primary"], to=(x, y, x + scale, y + scale))
    return img


class Modal(tk.Toplevel):
    def __init__(self, app, title, parent=None, band=True):
        super().__init__(parent or app.root)
        self.withdraw()
        self.app = app
        self.parent_modal = parent      # janela aberta de dentro de outra (ex.: condição no Editar passo)
        self.result = None
        self.title(title)
        if band:                        # faixa azul do "cartão" com o título
            tk.Label(self, text=title.strip().upper(), bg=PAL["primary"], fg=PAL["on_primary"], anchor="w",
                     padx=14, pady=5, font=BAND_FONT or ("Segoe UI Semibold", 11)).pack(fill="x")
        self.transient(parent or app.root)
        self.resizable(False, False)
        self.protocol("WM_DELETE_WINDOW", self.cancel)
        self.bind("<Escape>", lambda e: self.cancel())
        self.body = ttk.Frame(self, padding=14)
        self.body.pack(fill="both", expand=True)

    def add_buttons(self, ok_text="OK"):
        bf = ttk.Frame(self, padding=(14, 0, 14, 14))
        bf.pack(fill="x")
        ttk.Button(bf, text=tr("Cancelar"), command=self.cancel).pack(side="right")
        ttk.Button(bf, text=ok_text, command=self.ok).pack(side="right", padx=(0, 8))
        self.bind("<Return>", lambda e: self.ok())
        return bf

    def show(self):
        self.app.hooks.paused += 1
        try:
            self.update_idletasks()
            root = self.app.root
            if root.state() == "iconic":
                x = (self.winfo_screenwidth() - self.winfo_reqwidth()) // 2
                y = (self.winfo_screenheight() - self.winfo_reqheight()) // 3
            else:
                x = root.winfo_rootx() + (root.winfo_width() - self.winfo_reqwidth()) // 2
                y = root.winfo_rooty() + (root.winfo_height() - self.winfo_reqheight()) // 3
            self.geometry(f"+{max(0, x)}+{max(0, y)}")
            self.deiconify()
            self.wait_visibility()
            self.grab_set()
            self.focus_set()
            self.wait_window()
        finally:
            self.app.hooks.paused -= 1
            pm = self.parent_modal
            if pm is not None and pm.winfo_exists():
                safe_grab(pm)
                pm.focus_set()
        return self.result

    def apply(self):
        return True

    def ok(self):
        try:
            self.result = self.apply()
        except ValueError as e:
            messagebox.showerror(APP_NAME, str(e), parent=self)
            return
        self.destroy()

    def cancel(self):
        self.result = None
        self.destroy()


TYPE_LABELS = {
    "click": "Clique (apertar + soltar)",
    "key_press": "Tecla (apertar + soltar)",
    "move": "Mover o mouse",
    "mouse_down": "Botão do mouse: apertar",
    "mouse_up": "Botão do mouse: soltar",
    "wheel": "Rolagem",
    "key_down": "Tecla: apertar",
    "key_up": "Tecla: soltar",
    "wait": "Só esperar",
    "goto": "Ir para o passo # (salto)",
    "group": "Grupo (só organiza)",
    "if": "Se (condição)",
    "while": "Enquanto (condição)",
    "for": "Repetir N vezes",
    "when": "Quando (espera a condição, com tempo máximo)",
    "else": "Senão (quando a condição do Se/Quando for falsa)",
    "set_var": "Variável: definir valor",
    "add_var": "Variável: somar",
    "read_var": "Variável: ler da tela",
}
EDIT_TYPES = ["move", "mouse_down", "mouse_up", "wheel", "key_down", "key_up", "wait", "goto",
              "set_var", "add_var", "read_var"]
INSERT_TYPES = ["click", "key_press"] + EDIT_TYPES + list(BLOCK_TYPES)


class StepDialog(Modal):
    def __init__(self, app, step=None, insert=False, default_xy=(0, 0), n_selected=0, n_steps=1,
                 allow_else=False, var_names=()):
        super().__init__(app, tr("Inserir passo") if insert else tr("Editar passo"))
        st = dict(step) if step else {"type": "click", "wait": 100}
        if insert:
            # "Senão" só aparece quando o passo novo vai entrar direto dentro de um "Se" que ainda não tem
            self.types = INSERT_TYPES + (["else"] if allow_else else [])
        elif st["type"] in BLOCK_TYPES:
            self.types = list(BLOCK_TYPES)   # um bloco só vira outro tipo de bloco
        else:
            self.types = EDIT_TYPES
        self.insert = insert
        self.n_steps = n_steps
        x0, y0 = st.get("x", default_xy[0]), st.get("y", default_xy[1])
        b = self.body

        self.type_var = tk.StringVar(value=TYPE_LABELS[st["type"]])
        self.wait_var = tk.StringVar(value=str(st.get("wait", 0)))
        self.x_var = tk.StringVar(value=str(x0))
        self.y_var = tk.StringVar(value=str(y0))
        self.btn_var = tk.StringVar(value=BUTTON_PT[st.get("button", "left")])
        self.delta_var = tk.StringVar(value=str(st.get("delta", 120)))
        self.horiz_var = tk.BooleanVar(value=bool(st.get("horizontal", False)))
        self.hold_var = tk.StringVar(value="50")
        self.cam_var = tk.BooleanVar(value=bool(st.get("cam")))
        self.has_delta = "dx" in st
        self.dx_var = tk.StringVar(value=str(st.get("dx", 0)))
        self.dy_var = tk.StringVar(value=str(st.get("dy", 0)))
        self.key_vk = st.get("vk")
        self.key_scan = st.get("scan", 0)
        self.key_ext = st.get("ext", False)
        self.key_text = tk.StringVar(value=key_name(self.key_vk, self.key_scan, self.key_ext) if self.key_vk else "")
        self.name_var = tk.StringVar(value=st.get("name", ""))
        self.count_var = tk.StringVar(value=str(st.get("count", 2)))
        self.target_var = tk.StringVar(value=str(st.get("target", 1)))
        self.cond = normalize_cond(st.get("cond"))
        self.conds = {cond_kind(self.cond): self.cond}     # uma condição guardada por tipo (trocar e voltar)
        self.cond_text = tk.StringVar(value=cond_summary(self.cond))
        self.kind_var = tk.StringVar(value=tr(COND_KIND_LABELS[cond_kind(self.cond)]))
        self.every_var = tk.StringVar(value=str(st.get("every", WHEN_EVERY_DEFAULT)))
        self.limit_var = tk.StringVar(value=str(st.get("limit", WHEN_LIMIT_DEFAULT)))
        self.var_names = list(var_names)
        self.vname_var = tk.StringVar(value=st.get("name", self.var_names[0] if self.var_names else "")
                                      if st["type"] in VAR_STEPS else (self.var_names[0] if self.var_names else ""))
        self.value_var = tk.StringVar(value=str(st.get("value", "")))
        self.amount_var = tk.StringVar(value=format_number(st.get("amount", 1)))
        self.region = normalize_region(st.get("region"))
        self.read_mode = st.get("mode", "text") if st["type"] == "read_var" else "text"
        self.read_profile = st.get("profile", "") if st["type"] == "read_var" else ""
        self.read_look = dict(st.get("look") or {}) if st["type"] == "read_var" else {}
        self.pick_var = tk.StringVar(value=st.get("pick", "") if st["type"] == "read_var" else "")
        self.roman_var = tk.BooleanVar(value=bool(st.get("roman")) if st["type"] == "read_var" else False)
        self.mode_var = tk.StringVar(value=tr(READ_MODE_LABELS[self.read_mode]))
        self.region_text = tk.StringVar(value=self._read_summary())
        self.wrap_var = tk.BooleanVar(value=n_selected > 0)
        self.n_selected = n_selected

        ttk.Label(b, text=tr("Tipo:")).grid(row=0, column=0, sticky="w", pady=3)
        labels = [TYPE_LABELS[t] for t in self.types]
        cb = ttk.Combobox(b, textvariable=self.type_var, state="readonly",     # largura do maior nome: nada cortado
                          width=max(46, max(len(x) for x in labels) + 3), values=labels)
        cb.grid(row=0, column=1, sticky="w", pady=3)
        cb.bind("<<ComboboxSelected>>", lambda e: self._update_visibility())
        ttk.Label(b, text=tr("Espera antes deste passo (ms):")).grid(row=1, column=0, sticky="w", pady=3)
        ttk.Spinbox(b, textvariable=self.wait_var, from_=0, to=100000000, increment=50,
                    width=12).grid(row=1, column=1, sticky="w", pady=3)

        self.dyn = ttk.Frame(b)
        self.dyn.grid(row=2, column=0, columnspan=2, sticky="we", pady=(6, 0))

        # posição
        self.f_pos = ttk.Frame(self.dyn)
        ttk.Label(self.f_pos, text="X:").pack(side="left")
        ttk.Spinbox(self.f_pos, textvariable=self.x_var, from_=-100000, to=100000, width=8).pack(side="left", padx=(2, 10))
        ttk.Label(self.f_pos, text="Y:").pack(side="left")
        ttk.Spinbox(self.f_pos, textvariable=self.y_var, from_=-100000, to=100000, width=8).pack(side="left", padx=(2, 10))
        self.cap_btn = ttk.Button(self.f_pos, text=tr("Capturar posição do mouse (3 s)"), command=self._capture_pos)
        self.cap_btn.pack(side="left")
        # câmera de jogo 3D
        self.f_cam = ttk.Frame(self.dyn)
        ttk.Checkbutton(self.f_cam, text=tr("Na câmera de jogo 3D (cursor escondido)"),
                        variable=self.cam_var).pack(side="left")
        ttk.Label(self.f_cam, text=tr("(no modo Automático, não posiciona o cursor)"),
                  foreground=PAL["muted"]).pack(side="left", padx=6)
        self.f_delta = ttk.Frame(self.dyn)
        ttk.Label(self.f_delta, text=tr("Deslocamento relativo  Δx:")).pack(side="left")
        ttk.Spinbox(self.f_delta, textvariable=self.dx_var, from_=-100000, to=100000, width=7).pack(side="left", padx=(2, 10))
        ttk.Label(self.f_delta, text="Δy:").pack(side="left")
        ttk.Spinbox(self.f_delta, textvariable=self.dy_var, from_=-100000, to=100000, width=7).pack(side="left", padx=(2, 10))
        ttk.Button(self.f_delta, text=tr("⇄ Inverter vetor"), command=self._invert_delta).pack(side="left")
        ttk.Label(self.f_delta, text=tr("(usado na câmera; + = direita/baixo)"), foreground=PAL["muted"]).pack(side="left", padx=(8, 0))
        # botão
        self.f_btn = ttk.Frame(self.dyn)
        ttk.Label(self.f_btn, text=tr("Botão:")).pack(side="left")
        ttk.Combobox(self.f_btn, textvariable=self.btn_var, state="readonly", width=12,
                     values=[BUTTON_PT[x] for x in BUTTONS]).pack(side="left", padx=4)
        # rolagem
        self.f_wheel = ttk.Frame(self.dyn)
        ttk.Label(self.f_wheel, text=tr("Valor:")).pack(side="left")
        ttk.Spinbox(self.f_wheel, textvariable=self.delta_var, from_=-32760, to=32760, increment=120,
                    width=8).pack(side="left", padx=4)
        ttk.Checkbutton(self.f_wheel, text=tr("Horizontal"), variable=self.horiz_var).pack(side="left", padx=6)
        ttk.Label(self.f_wheel, text=tr("(120 = 1 clique da roda; positivo = para cima/direita)"),
                  foreground=PAL["muted"]).pack(side="left")
        # tecla
        self.f_key = ttk.Frame(self.dyn)
        ttk.Label(self.f_key, text=tr("Tecla:")).pack(side="left")
        ke = ttk.Entry(self.f_key, textvariable=self.key_text, width=18)
        ke.pack(side="left", padx=4)
        ke.bind("<KeyPress>", self._on_key_capture)
        ttk.Label(self.f_key, text=tr("(clique no campo e aperte a tecla)  ou:")).pack(side="left")
        self.key_choices = key_choice_list()
        kc = ttk.Combobox(self.f_key, state="readonly", width=16, values=[n for n, _ in self.key_choices])
        kc.pack(side="left", padx=4)
        kc.bind("<<ComboboxSelected>>", lambda e: self._set_key(self.key_choices[kc.current()][1]))
        # blocos e salto
        self.f_name = ttk.Frame(self.dyn)
        ttk.Label(self.f_name, text=tr("Nome (aparece na coluna Grupo(s)):")).pack(side="left")
        ttk.Entry(self.f_name, textvariable=self.name_var, width=28).pack(side="left", padx=4)
        self.f_count = ttk.Frame(self.dyn)
        ttk.Label(self.f_count, text=tr("Repetir o bloco")).pack(side="left")
        ttk.Spinbox(self.f_count, textvariable=self.count_var, from_=0, to=1000000, width=8).pack(side="left", padx=4)
        ttk.Label(self.f_count, text=tr("vez(es)   (0 = sem parar; o Interromper para)"), foreground=PAL["muted"]).pack(side="left")
        self.f_cond = ttk.Frame(self.dyn)
        cr = ttk.Frame(self.f_cond)
        cr.pack(anchor="w")
        ttk.Label(cr, text=tr("Condição:")).pack(side="left")
        kc2 = ttk.Combobox(cr, textvariable=self.kind_var, state="readonly", width=24,
                           values=[tr(COND_KIND_LABELS[k]) for k in COND_KINDS])
        kc2.pack(side="left", padx=4)
        kc2.bind("<<ComboboxSelected>>", lambda e: self._kind_changed())
        ttk.Button(cr, text=tr("Editar condição"), command=self._edit_cond).pack(side="left", padx=6)
        ttk.Label(self.f_cond, textvariable=self.cond_text, foreground=PAL["ink2"]).pack(anchor="w", pady=(3, 0))
        self.f_when = ttk.Frame(self.dyn)
        ttk.Label(self.f_when, text=tr("Checar a cada")).pack(side="left")
        ttk.Spinbox(self.f_when, textvariable=self.every_var, from_=WHEN_EVERY_MIN, to=60000, increment=100,
                    width=7).pack(side="left", padx=4)
        ttk.Label(self.f_when, text=tr("ms, por até")).pack(side="left")
        ttk.Spinbox(self.f_when, textvariable=self.limit_var, from_=0, to=86400000, increment=500,
                    width=8).pack(side="left", padx=4)
        ttk.Label(self.f_when, text=tr("ms (entra assim que bater; se o tempo acabar, pula o bloco)"),
                  foreground=PAL["muted"]).pack(side="left")
        # variáveis
        self.f_var = ttk.Frame(self.dyn)
        ttk.Label(self.f_var, text=tr("Variável:")).pack(side="left")
        ttk.Combobox(self.f_var, textvariable=self.vname_var, width=20, values=self.var_names).pack(side="left", padx=4)
        ttk.Label(self.f_var, text=tr("(nome livre; maiúsculas não importam)"), foreground=PAL["muted"]).pack(side="left")
        self.f_setval = ttk.Frame(self.dyn)
        ttk.Label(self.f_setval, text=tr("Valor:")).pack(side="left")
        ttk.Entry(self.f_setval, textvariable=self.value_var, width=24).pack(side="left", padx=4)
        ttk.Label(self.f_setval, text=tr("(número ou texto)"), foreground=PAL["muted"]).pack(side="left")
        self.f_add = ttk.Frame(self.dyn)
        ttk.Label(self.f_add, text=tr("Somar:")).pack(side="left")
        ttk.Entry(self.f_add, textvariable=self.amount_var, width=10).pack(side="left", padx=4)
        ttk.Label(self.f_add, text=tr("(negativo subtrai; a variável começa em 0)"), foreground=PAL["muted"]).pack(side="left")
        self.f_region = ttk.Frame(self.dyn)
        mr = ttk.Frame(self.f_region)
        mr.pack(anchor="w")
        ttk.Label(mr, text=tr("Ler:")).pack(side="left")
        mc = ttk.Combobox(mr, textvariable=self.mode_var, state="readonly", width=34,
                          values=[tr(READ_MODE_LABELS[m]) for m in READ_MODES])
        mc.pack(side="left", padx=4)
        mc.bind("<<ComboboxSelected>>", lambda e: self._mode_changed())
        ttk.Button(mr, text=tr("Configurar"), command=self._edit_region).pack(side="left", padx=6)
        ttk.Label(self.f_region, textvariable=self.region_text, foreground=PAL["ink2"]).pack(anchor="w", pady=(3, 0))
        self.f_pick = ttk.Frame(self.f_region)           # só para texto e números
        pr = ttk.Frame(self.f_pick)
        pr.pack(anchor="w")
        ttk.Label(pr, text=tr("Pegar só:")).pack(side="left")
        self.pick_sum = tk.StringVar(value=pick_summary(self.pick_var.get()))
        self.pick_var.trace_add("write", lambda *a: self.pick_sum.set(pick_summary(self.pick_var.get())))
        ttk.Label(pr, textvariable=self.pick_sum, foreground=PAL["ink2"]).pack(side="left", padx=4)
        pr2 = ttk.Frame(self.f_pick)
        pr2.pack(anchor="w", pady=(4, 0))
        self.rpick_btn = ttk.Button(pr2, text=tr("Escolher a parte"), command=self._read_pick, state="disabled")
        self.rpick_btn.pack(side="left")
        ttk.Checkbutton(pr2, text=tr("Romanos viram número (II = 2)"), variable=self.roman_var).pack(side="left", padx=(10, 0))
        ttk.Label(self.f_pick, text=tr("Primeiro \"Testar agora\"; depois \"Escolher a parte\" e marque no texto "
                                       "lido o que vai para a variável."),
                  foreground=PAL["muted"], wraplength=520, justify="left").pack(anchor="w", pady=(2, 0))
        self._pick_visibility()
        tr_ = ttk.Frame(self.f_region)
        tr_.pack(anchor="w", pady=(6, 0))
        self.rtest_btn = ttk.Button(tr_, text=tr("Testar agora"), command=self._read_test)
        self.rtest_btn.pack(side="left")
        self.rteach_btn = ttk.Button(tr_, text=tr("Leu errado? Ensinar"), command=self._read_teach, state="disabled")
        self.rteach_btn.pack(side="left", padx=6)
        self.read_last = None
        self.rresult = tk.StringVar(value=tr("Testar agora: 3 s para você ir ao jogo; depois mostra o valor que vai para a variável."))
        self.rresult_lbl = tk.Label(self.f_region, textvariable=self.rresult, anchor="w", justify="left", padx=8, pady=4,
                                    wraplength=520, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        self.rresult_lbl.pack(fill="x", pady=(6, 0))
        self.f_goto = ttk.Frame(self.dyn)
        ttk.Label(self.f_goto, text=tr("Ir para o passo #")).pack(side="left")
        ttk.Spinbox(self.f_goto, textvariable=self.target_var, from_=1, to=max(1, n_steps + 2), width=7).pack(side="left", padx=4)
        ttk.Label(self.f_goto, text=tr("(a macro continua a partir desse passo; o # acompanha se você inserir "
                                    "ou mover passos)"), foreground=PAL["muted"]).pack(side="left")
        self.f_wrap = ttk.Frame(self.dyn)
        if insert and n_selected:
            ttk.Checkbutton(self.f_wrap, text=tr("Colocar os {n_selected} passo(s) selecionado(s) dentro do bloco", n_selected=n_selected),
                            variable=self.wrap_var).pack(side="left")
        # segurar
        self.f_hold = ttk.Frame(self.dyn)
        ttk.Label(self.f_hold, text=tr("Segurar por (ms):")).pack(side="left")
        ttk.Spinbox(self.f_hold, textvariable=self.hold_var, from_=0, to=100000, increment=10,
                    width=8).pack(side="left", padx=4)

        self.add_buttons()
        self._update_visibility()

    def _code(self):
        label = self.type_var.get()
        for t in self.types:
            if TYPE_LABELS[t] == label:
                return t
        return self.types[0]

    def _update_visibility(self):
        t = self._code()
        if self.insert and t in BLOCK_TYPES + ("goto", "else") + VAR_STEPS and self.wait_var.get() == "100":
            self.wait_var.set("0")   # blocos e saltos normalmente não precisam de espera
        show = {
            "click": (self.f_pos, self.f_btn, self.f_hold, self.f_cam),
            "key_press": (self.f_key, self.f_hold),
            "move": (self.f_pos, self.f_cam, self.f_delta),
            "mouse_down": (self.f_pos, self.f_btn, self.f_cam),
            "mouse_up": (self.f_pos, self.f_btn, self.f_cam),
            "wheel": (self.f_pos, self.f_wheel, self.f_cam),
            "key_down": (self.f_key,),
            "key_up": (self.f_key,),
            "wait": (),
            "goto": (self.f_goto,),
            "group": (self.f_name, self.f_wrap),
            "if": (self.f_name, self.f_cond, self.f_wrap),
            "while": (self.f_name, self.f_cond, self.f_wrap),
            "for": (self.f_name, self.f_count, self.f_wrap),
            "when": (self.f_name, self.f_cond, self.f_when, self.f_wrap),
            "else": (),
            "set_var": (self.f_var, self.f_setval),
            "add_var": (self.f_var, self.f_add),
            "read_var": (self.f_var, self.f_region),
        }[t]
        for f in (self.f_pos, self.f_btn, self.f_wheel, self.f_key, self.f_hold, self.f_cam, self.f_delta,
                  self.f_name, self.f_count, self.f_cond, self.f_when, self.f_goto, self.f_wrap,
                  self.f_var, self.f_setval, self.f_add, self.f_region):
            f.pack_forget()
        for f in show:
            f.pack(anchor="w", pady=3)

    def _kind_changed(self):
        kind = next((k for k in COND_KINDS if tr(COND_KIND_LABELS[k]) == self.kind_var.get()), "image")
        if kind not in self.conds:
            self.conds[kind] = normalize_cond({"kind": kind, "name": self.var_names[0] if self.var_names else ""}
                                              if kind == "var" else {"kind": kind})
        self.cond = self.conds[kind]
        self.cond_text.set(cond_summary(self.cond))
        self._edit_cond()                # já abre a janela da condição

    def _edit_cond(self):
        res = open_cond_dialog(self.app, self.cond, parent=self, var_names=self.var_names)
        if res is not None:
            self.cond = self.conds[cond_kind(res)] = res
            self.cond_text.set(cond_summary(res))

    def _read_summary(self):
        r = region_summary(self.region)
        if self.read_mode in ("icons", "bar"):
            col = self.read_look.get("full")
            return tr("Região: {r}  ·  cor cheia {c}", r=r, c=col) if col else tr("Região: {r}  ·  falta escolher a cor", r=r)
        prof = self.read_profile or tr("Padrão (automático)")
        return tr("Região: {r}  ·  perfil do DDOCR: {p}", r=r, p=prof)

    def _pick_visibility(self):
        if self.read_mode in ("text", "digits"):
            self.f_pick.pack(anchor="w", pady=(6, 0), after=self.f_region.winfo_children()[1])
        else:
            self.f_pick.pack_forget()

    def _mode_changed(self):
        new = next((m for m in READ_MODES if tr(READ_MODE_LABELS[m]) == self.mode_var.get()), "text")
        if new != self.read_mode:
            self.read_mode = new
            self._pick_visibility()
            self.region_text.set(self._read_summary())
            self._edit_region()

    def _read_test(self):
        if not need_ddocr(self.app, self, text=self.read_mode in ("text", "digits")):
            return
        r = self.region
        if r["w"] <= 0 or r["h"] <= 0:
            messagebox.showinfo(APP_NAME, tr("Escolha a região primeiro (Configurar)."), parent=self)
            return
        if self.read_mode in ("icons", "bar") and not self.read_look.get("full"):
            messagebox.showinfo(APP_NAME, tr("Escolha a cor cheia (Configurar e clique na imagem)."), parent=self)
            return
        test_countdown(self, self.rtest_btn, lambda hidden: self._read_now(r, hidden))

    def _read_now(self, r, hidden):
        g = grab_region(r)
        val = None
        if g is not None:
            if self.read_mode in ("icons", "bar"):
                val = read_image_value(self.read_mode, *g, self.read_look)
            else:
                val = OCR.read(*g, profile=self.read_profile, digits=self.read_mode == "digits")
        restore_app_windows(hidden, self)
        text_mode = self.read_mode in ("text", "digits")
        self.read_last = (g, val) if g is not None and text_mode else None
        self.rteach_btn.configure(state="normal" if self.read_last else "disabled")
        self.rpick_btn.configure(state="normal" if self.read_last and val else "disabled")
        if val is None:
            self.rresult.set(tr("Não deu para ler: {e}", e=OCR.error if text_mode else tr("não consegui ler essa região da tela")))
            self.rresult_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
            return
        pick, roman = self.pick_var.get().strip(), self.roman_var.get()
        if text_mode and (pick or roman):
            got = pick_text(val, pick, roman)
            read = to_marked(val) if val.strip() else tr("(nada)")
            if got is None:
                self.rresult.set(tr("Não achei \"{p}\" no texto lido: {t}", p=pick, t=read))
                self.rresult_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
                return
            self.rresult.set(tr("A variável recebe agora: {v}", v=got or tr("(nada)")) + "\n" + tr("Texto lido: {t}", t=read))
            self.rresult_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])
            return
        shown = to_marked(val) if val.strip() else tr("(nada)")
        self.rresult.set(tr("A variável recebe agora: {v}", v=shown))
        self.rresult_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])

    def _read_pick(self):
        if not self.read_last or not self.read_last[1]:
            return
        res = PickDialog(self.app, self.read_last[1], self.pick_var.get(), self.roman_var, parent=self).show()
        if res is None:
            return
        self.pick_var.set(res)
        got = pick_text(self.read_last[1], res, self.roman_var.get())
        self.rresult.set(tr("A variável recebe agora: {v}", v=got or tr("(nada)")) + "\n"
                         + tr("Texto lido: {t}", t=to_marked(self.read_last[1])))
        self.rresult_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])

    def _read_teach(self):
        if not self.read_last:
            return
        name = TeachDialog(self.app, self.read_last[0], self.read_last[1] or "", self.read_profile, parent=self).show()
        if name:
            self.read_profile = name
            self.region_text.set(self._read_summary())
            self.rresult.set(tr("Perfil \"{p}\" treinado. Clique em \"Testar agora\" para conferir.", p=name))
            self.rresult_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])

    def _edit_region(self):
        need_ddocr(self.app, self, text=self.read_mode in ("text", "digits"))
        if self.read_mode in ("icons", "bar"):
            res = LookDialog(self.app, self.read_mode, self.region, self.read_look, parent=self).show()
            if res is not None:
                self.region, self.read_look = res["region"], res["look"]
        else:
            res = OcrRegionDialog(self.app, self.region, parent=self, digits=self.read_mode == "digits",
                                  profile=self.read_profile).show()
            if res is not None:
                self.region, self.read_profile = res["region"], res["profile"]
        self.region_text.set(self._read_summary())

    def _invert_delta(self):
        """Multiplica Δx e Δy por -1 (o movimento vai para o lado oposto)."""
        for var in (self.dx_var, self.dy_var):
            try:
                var.set(str(-int(var.get().strip() or 0)))
            except ValueError:
                pass  # valor inválido: deixa como está; o OK avisa

    def _capture_pos(self, remaining=3):
        if remaining > 0:
            self.cap_btn.configure(text=tr("Posicione o mouse: {remaining}", remaining=remaining), state="disabled")
            self.after(1000, lambda: self._capture_pos(remaining - 1))
            return
        x, y = get_cursor_pos()
        self.x_var.set(str(x))
        self.y_var.set(str(y))
        self.cap_btn.configure(text=tr("Capturar posição do mouse (3 s)"), state="normal")

    def _set_key(self, vk, scan=None, ext=None):
        self.key_vk = vk
        self.key_scan = scan if scan else user32.MapVirtualKeyW(vk, 0)
        self.key_ext = (vk in EXT_VKS) if ext is None else ext
        self.key_text.set(key_name(self.key_vk, self.key_scan, self.key_ext))

    def _on_key_capture(self, ev):
        vk = TK_KEYSYM_VK.get(ev.keysym, ev.keycode)
        if vk and 0 < vk < 255:
            self._set_key(vk)
        return "break"

    def apply(self):
        t = self._code()
        wait = _to_int(self.wait_var.get(), tr("Espera"), 0)
        out = []
        pos = {}
        if t in ("click", "move", "mouse_down", "mouse_up", "wheel"):
            pos = {"x": _to_int(self.x_var.get(), "X"), "y": _to_int(self.y_var.get(), "Y")}
            if self.cam_var.get():
                pos["cam"] = True
        delta = {}
        if t == "move":
            dx, dy = _to_int(self.dx_var.get(), "Δx"), _to_int(self.dy_var.get(), "Δy")
            if self.has_delta or dx or dy:
                delta = {"dx": dx, "dy": dy}
        button = BUTTON_FROM_PT.get(self.btn_var.get(), "left")
        if t in ("key_press", "key_down", "key_up") and not self.key_vk:
            raise ValueError(tr("Escolha a tecla."))
        key = {"vk": self.key_vk, "scan": self.key_scan, "ext": self.key_ext} if self.key_vk else {}
        if t in BLOCK_TYPES:
            start = {"wait": wait, "type": t, "name": self.name_var.get().strip()[:80]}
            if t in COND_BLOCKS:
                check_cond_ready(self.cond)
                start["cond"] = self.cond
            if t == "when":
                start["every"] = _to_int(self.every_var.get(), tr("Checar a cada (ms)"), WHEN_EVERY_MIN, 3600000)
                start["limit"] = _to_int(self.limit_var.get(), tr("Tempo máximo (ms)"), 0, 86400000)
            if t == "for":
                start["count"] = _to_int(self.count_var.get(), tr("Vezes"), 0)
            start = normalize_step(start)
            if not self.insert:
                return [start]
            self.wrap = bool(self.n_selected and self.wrap_var.get())
            return [start] if self.wrap else [start, {"wait": 0, "type": "end"}]
        if t == "else":
            return [normalize_step({"wait": wait, "type": "else"})]
        if t in VAR_STEPS:
            st = {"wait": wait, "type": t, "name": self.vname_var.get()}
            if t == "set_var":
                st["value"] = self.value_var.get()
            elif t == "add_var":
                st["amount"] = self.amount_var.get()
            elif self.region["w"] <= 0 or self.region["h"] <= 0:
                raise ValueError(tr("Escolha a região da tela de onde ler (Configurar)."))
            else:
                st["region"] = self.region
                st["mode"] = self.read_mode
                if self.read_mode in ("icons", "bar"):
                    if not self.read_look.get("full"):
                        raise ValueError(tr("Escolha a cor cheia (Configurar e clique na imagem)."))
                    st["look"] = self.read_look
                else:
                    if self.read_profile:
                        st["profile"] = self.read_profile
                    st["pick"] = self.pick_var.get()
                    st["roman"] = self.roman_var.get()
            return [normalize_step(st)]
        if t == "goto":
            return [normalize_step({"wait": wait, "type": "goto",
                                    "target": _to_int(self.target_var.get(), tr("Passo de destino"), 1,
                                                      max(1, self.n_steps + 2))})]
        if t == "click":
            hold = _to_int(self.hold_var.get(), tr("Segurar"), 0)
            out = [dict(wait=wait, type="mouse_down", button=button, **pos),
                   dict(wait=hold, type="mouse_up", button=button, **pos)]
        elif t == "key_press":
            hold = _to_int(self.hold_var.get(), tr("Segurar"), 0)
            out = [dict(wait=wait, type="key_down", **key), dict(wait=hold, type="key_up", **key)]
        elif t == "move":
            out = [dict(wait=wait, type=t, **pos, **delta)]
        elif t in ("mouse_down", "mouse_up"):
            out = [dict(wait=wait, type=t, button=button, **pos)]
        elif t == "wheel":
            delta = _to_int(self.delta_var.get(), tr("Valor da rolagem"), -32768, 32767)
            if delta == 0:
                raise ValueError(tr("O valor da rolagem não pode ser 0."))
            out = [dict(wait=wait, type=t, delta=delta, horizontal=self.horiz_var.get(), **pos)]
        elif t in KEY_TYPES:
            out = [dict(wait=wait, type=t, **key)]
        else:
            out = [dict(wait=wait, type="wait")]
        return [normalize_step(s) for s in out]


def _all_toplevels(w):
    out = []
    for c in w.winfo_children():
        if isinstance(c, tk.Toplevel):
            out.append(c)
        out += _all_toplevels(c)
    return out


def geometry_on_screen(geo):
    """A barra de título da janela "LxA+X+Y" cai em algum monitor? (o Windows põe a janela minimizada em
    -32000,-32000; guardar isso fazia o app abrir fora da tela)."""
    m = re.fullmatch(r"(\d+)x(\d+)\+(-?\d+)\+(-?\d+)", geo or "")
    if not m:
        return False
    w, _, x, y = map(int, m.groups())
    if x <= -30000 or y <= -30000:
        return False
    try:
        pt = wintypes.POINT(x + min(w, 400) // 2, y + 8)
        return bool(ctypes.windll.user32.MonitorFromPoint(pt, 0))     # 0 = nenhum monitor -> NULL
    except Exception:
        return True


def safe_grab(win, tries=40):
    """grab_set só quando a janela está na tela. Com o app minimizado as janelas de diálogo somem junto,
    e o grab daria erro; então tenta de novo a cada 0,1 s (até 4 s)."""
    try:
        if not win.winfo_exists():
            return
        if win.winfo_viewable():
            win.grab_set()
            return
    except tk.TclError:
        pass
    if tries > 0:
        try:
            win.after(100, lambda: safe_grab(win, tries - 1))
        except tk.TclError:
            pass


def guard_minimize(root):
    """Com uma janela de diálogo aberta (grab), o Tk ignora o clique na barra de tarefas para restaurar a janela
    principal minimizada, e o app ficava preso minimizado (nem Alt+Tab). Ao minimizar, solta o grab;
    ao voltar, devolve o grab e o foco à janela de diálogo."""
    held = {"w": None}

    def unmap(e):
        if e.widget is not root:
            return
        try:
            g = root.grab_current()
            if g is not None and root.state() == "iconic":
                held["w"] = g
                g.grab_release()
        except tk.TclError:
            pass

    def remap(e):
        if e.widget is not root:
            return
        g, held["w"] = held["w"], None
        if g is not None:
            def back():
                try:
                    if g.winfo_exists():
                        g.lift()
                        safe_grab(g)
                        g.focus_force()
                except tk.TclError:
                    pass
            root.after(50, back)
    root.bind("<Unmap>", unmap, add="+")
    root.bind("<Map>", remap, add="+")


def hide_app_windows(widget):
    """Esconde todas as janelas do app (principal, Inserir passo, condição, print...) para ler ou fotografar
    o que está atrás delas (o jogo). Devolve o que foi escondido, para restore_app_windows().
    Se a principal estava minimizada (você minimizou para ver o jogo), ela volta ao fim, com o resultado."""
    root = widget._root()
    hidden = []
    try:
        if root.state() == "iconic":
            hidden.append((root, "iconic"))
    except tk.TclError:
        pass
    for w in [root] + _all_toplevels(root):
        try:
            if w.winfo_exists() and w.winfo_viewable():
                hidden.append((w, w.state() if w is root else None))
                w.withdraw()
        except tk.TclError:
            pass
    widget.update()
    return hidden


def restore_app_windows(hidden, focus=None):
    """Mostra de novo as janelas escondidas (a principal primeiro) e devolve o foco à janela de diálogo."""
    for w, st in hidden:
        try:
            if w.winfo_exists():
                w.deiconify()
                if st == "zoomed":
                    w.state("zoomed")
        except tk.TclError:
            pass
    if focus is not None and focus.winfo_exists():
        try:
            focus.update()
            focus.lift()
            safe_grab(focus)                     # não espera a janela aparecer (podia travar)
            focus.focus_force()
        except tk.TclError:
            pass


def test_countdown(widget, btn, then, remaining=3):
    """"Testar agora": 3 s para voltar ao jogo; depois esconde todas as janelas do app e chama then(hidden)."""
    if not widget.winfo_exists():
        return
    if remaining > 0:
        btn.configure(text=tr("Testando em {remaining} s", remaining=remaining), state="disabled")
        widget.after(1000, lambda: test_countdown(widget, btn, then, remaining - 1))
        return
    btn.configure(text=tr("Testar agora"), state="normal")
    hidden = hide_app_windows(widget)
    widget.after(250, lambda: then(hidden))


class PrintShotMixin:
    """"Print em 3 s" das janelas de condição: esconde as janelas, tira o print da tela inteira e mostra
    no ScreenshotViewer (modo "pixel" no Comparar imagem; modo "region" na região do texto)."""
    viewer_mode = "pixel"

    def _print_later(self, remaining=3):
        """Conta 3 s (tempo de voltar para o jogo), esconde estas janelas e tira um print da tela inteira.
        Depois você escolhe os pixels clicando no print, sem precisar do mouse dentro do jogo."""
        if not self.winfo_exists():
            return
        if remaining > 0:
            self.shot_btn.configure(text=tr("Print em {remaining} s", remaining=remaining), state="disabled")
            if self.viewer is not None and self.viewer.winfo_exists():
                self.viewer.shot_btn.configure(text=tr("Print em {remaining} s", remaining=remaining), state="disabled")
            self.after(1000, lambda: self._print_later(remaining - 1))
            return
        self._hidden = hide_app_windows(self)     # nenhuma janela do app no print
        self.after(250, self._take_print)

    def _test_countdown(self, remaining, then):
        test_countdown(self, self.test_btn, then, remaining)

    def _take_print(self):
        try:
            shot = screen_capture()
        except Exception:
            log_exception("print da tela")
            shot = None
        if not self.winfo_exists():
            return
        viewer = self.viewer if self.viewer is not None and self.viewer.winfo_exists() else None
        restore_app_windows([h for h in getattr(self, "_hidden", []) if h[0] is not viewer], self)
        self._hidden = []
        self.shot_btn.configure(text=getattr(self, "shot_label", None) or tr("Print em 3 s"), state="normal")
        if shot is None:
            if self.viewer is not None and self.viewer.winfo_exists():
                self.viewer.deiconify()
                self.viewer.shot_btn.configure(text=tr("Tirar outro print em 3 s"), state="normal")
            messagebox.showwarning(APP_NAME, tr("Não consegui tirar o print da tela."), parent=self)
            return
        raw = shot[4]
        if not (any(raw[0::4]) or any(raw[1::4]) or any(raw[2::4])):
            messagebox.showwarning(APP_NAME, (
                tr("O print saiu todo preto. Isso acontece com jogos em tela cheia exclusiva:\n"
                "troque o jogo para \"janela sem bordas\" (ou \"tela cheia em janela\") e tente de novo.")),
                parent=self)
        beep("start", self.app.cfg["beep"])
        if self.viewer is not None and self.viewer.winfo_exists():
            self.viewer.set_shot(shot)
            self.viewer.deiconify()
            self.viewer.lift()
        else:
            self.viewer = ScreenshotViewer(self, shot)


class ImageCondDialog(PrintShotMixin, Modal):
    """Programa a condição "imagem na tela": lista de pixels (posição + cor) e como combiná-los.
    Jeito principal: com esta janela aberta, ponha o mouse no ponto e aperte o atalho de Gravar."""

    def __init__(self, app, cond, parent=None):
        super().__init__(app, tr("Comparar imagem (cor de pixels na tela)"), parent=parent)
        self.cond = normalize_cond(cond)
        self.pixels = [dict(p) for p in self.cond["pixels"]]
        self.swatches = {}
        b = self.body
        rk = app.hk_name("record")
        sk, dk = app.hk_name("save"), app.hk_name("discard")
        ttk.Label(b, justify="left", text=(
            tr("Ponha o mouse em cima do ponto (no jogo ou programa) e aperte {rk}: o app guarda a posição\ne a cor daquele pixel. Pode adicionar vários. A condição é checada na hora em que o passo roda.", rk=rk))
                  ).grid(row=0, column=0, columnspan=3, sticky="w")
        ttk.Label(b, foreground=PAL["link"], font=("Segoe UI", 9, "bold"), text=(
            tr("Terminou?  {sk} = salvar e fechar     {dk} = cancelar     (funcionam com o jogo na frente)", sk=sk, dk=dk))
                  ).grid(row=7, column=0, columnspan=3, sticky="w", pady=(8, 0))
        tf = ttk.Frame(b)
        tf.grid(row=1, column=0, columnspan=3, sticky="we", pady=(8, 4))
        self.tree = ttk.Treeview(tf, columns=("x", "y", "cor", "agora"), show="tree headings", height=7,
                                 selectmode="extended")
        self.tree.heading("#0", text="#")
        self.tree.column("#0", width=60, stretch=False)
        for c, t, w in (("x", "X", 60), ("y", "Y", 60), ("cor", tr("Cor guardada"), 110), ("agora", tr("Agora na tela"), 170)):
            self.tree.heading(c, text=t)
            self.tree.column(c, width=w, anchor="center" if c != "agora" else "w")
        self.tree.pack(side="left", fill="both", expand=True)
        sb = ttk.Scrollbar(tf, orient="vertical", command=self.tree.yview)
        self.tree.configure(yscrollcommand=sb.set)
        sb.pack(side="right", fill="y")
        self.tree.tag_configure("hit", foreground=PAL.get("ok_ink_tree", PAL["ok_ink"]))
        self.tree.tag_configure("miss", foreground=PAL.get("bad_ink_tree", PAL["bad_ink"]))
        self.tree.bind("<Delete>", lambda e: self._remove())

        bb = ttk.Frame(b)
        bb.grid(row=2, column=0, columnspan=3, sticky="w")
        ttk.Button(bb, text=tr("Adicionar pixel do mouse ({rk})", rk=rk), command=self.add_from_cursor).pack(side="left")
        self.cap_btn = ttk.Button(bb, text=tr("Adicionar em 3 s"), command=self._capture_later)
        self.cap_btn.pack(side="left", padx=4)
        self.shot_btn = ttk.Button(bb, text=tr("Print em 3 s"), command=self._print_later)
        self.shot_btn.pack(side="left", padx=4)
        self.viewer = None       # janela com o print (escolher os pixels clicando na imagem)
        ttk.Button(bb, text=tr("Pegar a cor de novo"), command=self._recolor).pack(side="left", padx=4)
        ttk.Button(bb, text=tr("Remover"), command=self._remove).pack(side="left", padx=4)

        self.mouse_text = tk.StringVar()
        mf = ttk.Frame(b)
        mf.grid(row=3, column=0, columnspan=3, sticky="w", pady=(8, 0))
        ttk.Label(mf, textvariable=self.mouse_text).pack(side="left")
        self.mouse_swatch = tk.Label(mf, width=3, relief="solid", borderwidth=1)
        self.mouse_swatch.pack(side="left", padx=6)

        ttk.Label(b, text=tr("Combinar:")).grid(row=4, column=0, sticky="w", pady=(10, 3))
        self.op_var = tk.StringVar(value=COND_OP_LABELS[self.cond["op"]])
        ttk.Combobox(b, textvariable=self.op_var, state="readonly", width=46,
                     values=[COND_OP_LABELS[o] for o in COND_OPS]).grid(row=4, column=1, columnspan=2, sticky="w",
                                                                        pady=(10, 3))
        ttk.Label(b, text=tr("Tolerância de cor:")).grid(row=5, column=0, sticky="w", pady=3)
        tolf = ttk.Frame(b)
        tolf.grid(row=5, column=1, columnspan=2, sticky="w")
        self.tol_var = tk.StringVar(value=str(self.cond["tol"]))
        ttk.Spinbox(tolf, textvariable=self.tol_var, from_=0, to=255, width=6).pack(side="left")
        ttk.Label(tolf, text=tr("(0 = cor exata; 8 = aceita pequenas variações de luz; máx. 255)"),
                  foreground=PAL["muted"]).pack(side="left", padx=6)
        self.result_text = tk.StringVar()
        self.result_lbl = tk.Label(b, textvariable=self.result_text, anchor="w", padx=8, pady=4,
                                   font=("Segoe UI", 9, "bold"))
        self.result_lbl.grid(row=6, column=0, columnspan=3, sticky="we", pady=(10, 0))
        self.add_buttons(tr("Salvar ({sk})", sk=sk))
        self.attributes("-topmost", True)   # fica visível por cima do jogo enquanto você escolhe os pixels
        self._fill()
        self._job = None
        app._pick_target = self
        app.hooks.pick_mode = True
        self._tick()

    def destroy(self):
        if getattr(self, "_job", None):
            try:
                self.after_cancel(self._job)
            except tk.TclError:
                pass
            self._job = None
        if getattr(self.app, "_pick_target", None) is self:
            self.app._pick_target = None
            self.app.hooks.pick_mode = False
        super().destroy()

    def _swatch(self, color):
        img = self.swatches.get(color)
        if img is None:
            img = tk.PhotoImage(master=self, width=18, height=12)
            img.put(color, to=(0, 0, 18, 12))
            self.swatches[color] = img
        return img

    def _fill(self):
        sel = self.tree.selection()
        self.tree.delete(*self.tree.get_children())
        for i, p in enumerate(self.pixels):
            self.tree.insert("", "end", iid=str(i), text=f" {i + 1}", image=self._swatch(p["color"]),
                             values=(p["x"], p["y"], p["color"], ""))
        keep = [s for s in sel if self.tree.exists(s)]
        if keep:
            self.tree.selection_set(keep)

    def _current(self):
        """Condição como está na tela agora (para testar ao vivo)."""
        try:
            tol = _to_int(self.tol_var.get(), tr("Tolerância"), 0, 255)
        except ValueError:
            tol = self.cond["tol"]
        op = next((o for o, lbl in COND_OP_LABELS.items() if lbl == self.op_var.get()), "and")
        return {"op": op, "tol": tol, "pixels": [dict(p) for p in self.pixels]}

    def _tick(self):
        """Atualiza 4× por segundo: posição/cor do mouse e se cada pixel bate agora."""
        t0 = time.perf_counter()
        try:
            x, y = get_cursor_pos()
            pts = [(p["x"], p["y"]) for p in self.pixels]
            cols = screen_colors(pts + [(x, y)])      # uma leitura só da tela por atualização
            now, c = cols[:-1], cols[-1]
            ctext = rgb_hex(c) if c else "—"
            self.mouse_text.set(tr("Mouse agora:  X {x}   Y {y}   cor {ctext}", x=x, y=y, ctext=ctext))
            if c:
                self.mouse_swatch.configure(bg=ctext)
            cond = self._current()
            res, hits = eval_cond(cond, lambda _pts: now)
            for i, (p, h, n) in enumerate(zip(self.pixels, hits, now)):
                if self.tree.exists(str(i)):
                    self.tree.set(str(i), "agora", (tr("✓ bate  ") if h else tr("✗ não bate  ")) + (rgb_hex(n) if n else "—"))
                    self.tree.item(str(i), tags=("hit" if h else "miss",))
            if not self.pixels:
                self.result_text.set(tr("Resultado agora: FALSO (nenhum pixel na lista)"))
                self.result_lbl.configure(bg=PAL["chip_bg"], fg=PAL["ink2"])
            else:
                self.result_text.set(tr("Resultado agora: ") + (tr("VERDADEIRO — entra no bloco (ou repete)") if res
                                                            else tr("FALSO — pula o bloco (ou sai da repetição)")))
                self.result_lbl.configure(bg=PAL["ok_bg"] if res else PAL["info_bg"], fg=PAL["ok_ink"] if res else PAL["info_ink"])
        except tk.TclError:
            return
        except Exception:
            log_exception("comparar imagem")
        # se ler a tela ficou lento (jogo pesado), atualiza menos vezes: a janela nunca para de responder
        spent = time.perf_counter() - t0
        self._job = self.after(max(250, int(spent * 4000)), self._tick)

    def add_from_cursor(self):
        if len(self.pixels) >= MAX_PIXELS:
            messagebox.showinfo(APP_NAME, tr("Máximo de {MAX_PIXELS} pixels.", MAX_PIXELS=MAX_PIXELS), parent=self)
            return
        x, y = get_cursor_pos()
        c = screen_colors([(x, y)])[0]
        if c is None:
            messagebox.showwarning(APP_NAME, tr("Não consegui ler a cor nesse ponto da tela."), parent=self)
            return
        self.add_pixel(x, y, rgb_hex(c))

    def add_pixel(self, x, y, color):
        """Põe um pixel na lista (do mouse ou de um clique no print). False se a lista está cheia."""
        if len(self.pixels) >= MAX_PIXELS:
            messagebox.showinfo(APP_NAME, tr("Máximo de {MAX_PIXELS} pixels.", MAX_PIXELS=MAX_PIXELS), parent=self.viewer or self)
            return False
        self.pixels.append({"x": int(x), "y": int(y), "color": color})
        self._fill()
        last = str(len(self.pixels) - 1)
        self.tree.selection_set(last)
        self.tree.see(last)
        if self.viewer is not None and self.viewer.winfo_exists():
            self.viewer.draw_marks()
        beep("start", self.app.cfg["beep"])
        return True

    def _capture_later(self, remaining=3):
        if remaining > 0:
            self.cap_btn.configure(text=tr("Posicione o mouse: {remaining}", remaining=remaining), state="disabled")
            self.after(1000, lambda: self._capture_later(remaining - 1))
            return
        self.cap_btn.configure(text=tr("Adicionar em 3 s"), state="normal")
        self.add_from_cursor()

    def _recolor(self):
        sel = sorted(int(i) for i in self.tree.selection())
        if not sel:
            messagebox.showinfo(APP_NAME, tr("Selecione na lista o(s) pixel(s) para pegar a cor atual da tela."),
                                parent=self)
            return
        cols = screen_colors([(self.pixels[i]["x"], self.pixels[i]["y"]) for i in sel])
        for i, c in zip(sel, cols):
            if c:
                self.pixels[i]["color"] = rgb_hex(c)
        self._fill()

    def _remove(self):
        sel = sorted((int(i) for i in self.tree.selection()), reverse=True)
        for i in sel:
            del self.pixels[i]
        self._fill()
        if self.viewer is not None and self.viewer.winfo_exists():
            self.viewer.draw_marks()

    def remove_pixel(self, i):
        """Tira o pixel i da lista (clique direito na marcação do print)."""
        if 0 <= i < len(self.pixels):
            p = self.pixels.pop(i)
            self._fill()
            if self.viewer is not None and self.viewer.winfo_exists():
                self.viewer.draw_marks()
                self.viewer.hover_text.set(tr("Pixel {v0} tirado (X {v1}  Y {v2}  {v3})", v0=i + 1, v1=p['x'], v2=p['y'], v3=p['color']))
            beep("discard", self.app.cfg["beep"])

    def apply(self):
        _to_int(self.tol_var.get(), tr("Tolerância"), 0, 255)
        return normalize_cond(self._current())


class ScreenshotViewer(tk.Toplevel):
    """Print da tela tirado pelo "Print em 3 s", reduzido a 50%. Clique na imagem = adiciona o pixel
    com a cor do print; clique direito numa marcação = tira o pixel. Roda do mouse = zoom no ponto do
    mouse; arrastar com o botão do meio (a roda) = mover.
    É filha da janela "Comparar imagem" (que tem o grab), por isso as duas respondem ao mesmo tempo."""

    def __init__(self, dlg, shot):
        super().__init__(dlg)
        self.dlg = dlg
        self.mode = getattr(dlg, "viewer_mode", "pixel")
        self._drag = None
        self.title(tr("Print da tela — clique no ponto para adicionar o pixel") if self.mode == "pixel"
                   else tr("Print da tela — arraste para marcar a região"))
        self.transient(dlg)
        self.resizable(False, False)
        self.attributes("-topmost", True)
        self.protocol("WM_DELETE_WINDOW", self.destroy)
        self.bind("<Escape>", lambda e: self.destroy())
        self.help_lbl = ttk.Label(self, padding=(10, 8, 10, 4), foreground=PAL["link"], text=(
            tr("Clique num ponto para adicionar o pixel (com a cor do print)  •  clique direito na marcação "
            "= tira o pixel  •  roda = zoom  •  arrastar com a roda apertada = mover a imagem")
            if self.mode == "pixel" else
            tr("Arraste com o botão esquerdo em volta do lugar do texto (deixe uma folga)  •  roda = zoom  •  "
               "arrastar com a roda apertada = mover a imagem")))
        self.help_lbl.pack(fill="x")
        self.canvas = tk.Canvas(self, highlightthickness=0, borderwidth=0, background="#202020", cursor="crosshair")
        self.canvas.pack(padx=10)
        bot = ttk.Frame(self, padding=(10, 6, 10, 0))
        bot.pack(fill="x")
        ttk.Button(bot, text="−", width=3, command=lambda: self.zoom_step(-1)).pack(side="left")
        ttk.Button(bot, text="+", width=3, command=lambda: self.zoom_step(1)).pack(side="left", padx=(4, 0))
        ttk.Button(bot, text=tr("Tela inteira"), command=self.fit).pack(side="left", padx=4)
        self.zoom_text = tk.StringVar()
        ttk.Label(bot, textvariable=self.zoom_text, width=11).pack(side="left", padx=(4, 0))
        ttk.Button(bot, text=tr("Fechar print"), command=self.destroy).pack(side="right")
        self.shot_btn = ttk.Button(bot, text=tr("Tirar outro print em 3 s"), command=dlg._print_later)
        self.shot_btn.pack(side="right", padx=6)
        hov = ttk.Frame(self, padding=(10, 4, 10, 10))
        hov.pack(fill="x")
        self.hover_text = tk.StringVar(value=tr("Passe o mouse na imagem"))
        ttk.Label(hov, textvariable=self.hover_text).pack(side="left")
        self.hover_swatch = tk.Label(hov, width=3, relief="solid", borderwidth=1)
        self.hover_swatch.pack(side="left", padx=6)
        c = self.canvas
        c.bind("<Button-1>", self._click)
        c.bind("<B1-Motion>", self._drag_move)
        c.bind("<ButtonRelease-1>", self._drag_end)
        c.bind("<Motion>", self._hover)
        c.bind("<Leave>", lambda e: self.hover_text.set(tr("Passe o mouse na imagem")))
        c.bind("<ButtonPress-2>", self._pan_start)        # botão do meio (roda) arrasta a imagem
        c.bind("<B2-Motion>", self._pan_move)
        c.bind("<Button-3>", self._right_click)            # botão direito tira o pixel marcado
        self.bind("<MouseWheel>", self._wheel)
        self.bind("<plus>", lambda e: self.zoom_step(1))
        self.bind("<KP_Add>", lambda e: self.zoom_step(1))
        self.bind("<minus>", lambda e: self.zoom_step(-1))
        self.bind("<KP_Subtract>", lambda e: self.zoom_step(-1))
        self.set_shot(shot)
        self._place()
        self.focus_set()

    # -------------------------------------------------- imagem e zoom
    def set_shot(self, shot):
        self.vx, self.vy, self.W, self.H, self.raw = shot
        W, H, raw = self.W, self.H, self.raw
        rgb = bytearray(W * H * 3)          # BGRA -> RGB (fatias: rápido mesmo com 4K)
        rgb[0::3], rgb[1::3], rgb[2::3] = raw[2::4], raw[1::4], raw[0::4]
        self.src = tk.PhotoImage(master=self, data=b"P6 %d %d 255\n" % (W, H) + bytes(rgb), format="PPM")
        del rgb
        sw, sh = self.winfo_screenwidth(), self.winfo_screenheight()
        # 50% da tela; se ainda não couber (vários monitores), reduz mais
        k = max(2, math.ceil(W / (sw * 0.92)), math.ceil(H / (sh * 0.78)))
        self.cw, self.ch = W // k, H // k
        self.canvas.configure(width=self.cw, height=self.ch)
        self.help_lbl.configure(wraplength=self.cw)
        self.levels = [("sub", j) for j in range(k, 1, -1)] + [("zoom", z) for z in (1, 2, 4, 8, 16, 32)]
        self.fit()

    def _scale(self):
        mode, n = self.levels[self.level]
        return n if mode == "zoom" else 1.0 / n

    def fit(self):
        self.level, self.ox, self.oy = 0, 0, 0
        self.render()

    def zoom_step(self, d, cx=None, cy=None):
        new = min(max(0, self.level + d), len(self.levels) - 1)
        if new == self.level:
            return
        if cx is None:
            cx, cy = self.cw / 2, self.ch / 2
        s = self._scale()
        px, py = self.ox + cx / s, self.oy + cy / s       # ponto do print que está sob o mouse
        self.level = new
        s = self._scale()
        self.ox, self.oy = px - cx / s, py - cy / s       # continua sob o mouse depois do zoom
        self.render()

    def render(self):
        s = self._scale()
        rw, rh = self.cw / s, self.ch / s
        self.ox = int(min(max(0, self.ox), max(0, self.W - rw)))
        self.oy = int(min(max(0, self.oy), max(0, self.H - rh)))
        x1, y1 = min(self.W, self.ox + math.ceil(rw)), min(self.H, self.oy + math.ceil(rh))
        mode, n = self.levels[self.level]
        img = tk.PhotoImage(master=self)
        img.tk.call(img, "copy", self.src, "-from", self.ox, self.oy, x1, y1,
                    "-zoom" if mode == "zoom" else "-subsample", n, n)
        self.view_img = img
        self.canvas.delete("all")
        self.canvas.create_image(0, 0, anchor="nw", image=img)
        pct = s * 100
        self.zoom_text.set(f"Zoom {pct:.0f}%" if pct >= 1 else f"Zoom {pct:.1f}%")
        self.draw_marks()

    def draw_marks(self):
        """Marca na imagem os pixels que já estão na lista (com o número), ou a região escolhida."""
        c = self.canvas
        c.delete("mark")
        s = self._scale()
        if self.mode == "region":
            r = self._drag[2] if self._drag and self._drag[2] else self.dlg.region_now()
            if r and r["w"] > 0 and r["h"] > 0:
                x0, y0 = (r["x"] - self.vx - self.ox) * s, (r["y"] - self.vy - self.oy) * s
                x1, y1 = x0 + r["w"] * s, y0 + r["h"] * s
                c.create_rectangle(x0 - 1, y0 - 1, x1 + 1, y1 + 1, outline="black", width=1, tags="mark")
                c.create_rectangle(x0, y0, x1, y1, outline="#ffd400", width=2, tags="mark")
            return
        r = max(4, s / 2 + 3)
        for i, p in enumerate(self.dlg.pixels):
            cx = (p["x"] - self.vx - self.ox + 0.5) * s
            cy = (p["y"] - self.vy - self.oy + 0.5) * s
            if -r <= cx <= self.cw + r and -r <= cy <= self.ch + r:
                c.create_rectangle(cx - r - 1, cy - r - 1, cx + r + 1, cy + r + 1, outline="black", width=1, tags="mark")
                c.create_rectangle(cx - r, cy - r, cx + r, cy + r, outline="#ffd400", width=2, tags="mark")
                ty, anc = (cy - r - 2, "sw") if cy - r > 16 else (cy + r + 2, "nw")   # perto do topo: número embaixo
                c.create_text(cx + r + 3, ty, anchor=anc, text=str(i + 1), fill="#ffd400",
                              font=("Segoe UI", 9, "bold"), tags="mark")

    # -------------------------------------------------- mouse
    def _src_at(self, cx, cy):
        s = self._scale()
        sx, sy = int(self.ox + cx / s), int(self.oy + cy / s)
        if 0 <= sx < self.W and 0 <= sy < self.H and 0 <= cx < self.cw and 0 <= cy < self.ch:
            return sx, sy
        return None

    def _color_at(self, sx, sy):
        o = (sy * self.W + sx) * 4
        return rgb_hex((self.raw[o + 2], self.raw[o + 1], self.raw[o]))

    def _hover(self, e):
        p = self._src_at(e.x, e.y)
        if p is None:
            return
        col = self._color_at(*p)
        self.hover_text.set(tr("Print:  X {v0}   Y {v1}   cor {col}", v0=p[0] + self.vx, v1=p[1] + self.vy, col=col))
        self.hover_swatch.configure(bg=col)

    def _click(self, e):
        p = self._src_at(e.x, e.y)
        if p is None:
            return
        if self.mode == "region":
            self._drag = (p[0] + self.vx, p[1] + self.vy, None)
            return
        self.dlg.add_pixel(p[0] + self.vx, p[1] + self.vy, self._color_at(*p))

    def _drag_rect(self, e):
        s = self._scale()
        cx, cy = min(max(0, e.x), self.cw - 1), min(max(0, e.y), self.ch - 1)
        x = int(self.ox + cx / s) + self.vx
        y = int(self.oy + cy / s) + self.vy
        x0, y0 = self._drag[0], self._drag[1]
        return {"x": min(x0, x), "y": min(y0, y), "w": abs(x - x0) + 1, "h": abs(y - y0) + 1}

    def _drag_move(self, e):
        if self.mode == "region" and self._drag:
            self._drag = self._drag[:2] + (self._drag_rect(e),)
            r = self._drag[2]
            self.hover_text.set(tr("Região: {r}", r=region_summary(r)))
            self.draw_marks()

    def _drag_end(self, e):
        if self.mode != "region" or not self._drag:
            return
        r = self._drag_rect(e)
        self._drag = None
        if r["w"] >= 4 and r["h"] >= 4:
            self.dlg.set_region(r)
            self.hover_text.set(tr("Região escolhida: {r}", r=region_summary(r)))
        else:
            self.hover_text.set(tr("Arraste para desenhar um retângulo (um clique só não marca a região)"))
        self.draw_marks()

    def _mark_at(self, cx, cy):
        """Pixel da lista cuja marcação está sob o ponto (cx, cy) do canvas; None se nenhum."""
        s = self._scale()
        r = max(4, s / 2 + 3) + 3      # um pouco maior que o quadradinho, para acertar fácil
        best = None
        for i, p in enumerate(self.dlg.pixels):
            mx = (p["x"] - self.vx - self.ox + 0.5) * s
            my = (p["y"] - self.vy - self.oy + 0.5) * s
            d = max(abs(mx - cx), abs(my - cy))
            if d <= r and (best is None or d < best[0]):
                best = (d, i)
        return None if best is None else best[1]

    def _right_click(self, e):
        if self.mode == "region":
            return
        i = self._mark_at(e.x, e.y)
        if i is None:
            self.hover_text.set(tr("Clique direito em cima de uma marcação amarela para tirar o pixel"))
            return
        self.dlg.remove_pixel(i)

    def _wheel(self, e):
        cx = self.canvas.winfo_pointerx() - self.canvas.winfo_rootx()
        cy = self.canvas.winfo_pointery() - self.canvas.winfo_rooty()
        if not (0 <= cx < self.cw and 0 <= cy < self.ch):
            cx = cy = None
        self.zoom_step(1 if e.delta > 0 else -1, cx, cy)

    def _pan_start(self, e):
        self._pan = (e.x, e.y, self.ox, self.oy)

    def _pan_move(self, e):
        x0, y0, ox, oy = self._pan
        s = self._scale()
        self.ox, self.oy = ox - (e.x - x0) / s, oy - (e.y - y0) / s
        self.render()

    def _place(self):
        """Põe o print ao lado da janela "Comparar imagem" (se couber), senão no centro da tela."""
        self.update_idletasks()
        sw, sh = self.winfo_screenwidth(), self.winfo_screenheight()
        w, h = self.winfo_reqwidth(), self.winfo_reqheight()
        dw = max(self.dlg.winfo_width(), self.dlg.winfo_reqwidth())
        y = max(0, (sh - h) // 3)
        if dw + w + 30 <= sw:
            x0 = max(0, (sw - dw - w - 10) // 2)
            self.dlg.geometry(f"+{x0}+{max(0, self.dlg.winfo_y())}")
            self.geometry(f"+{x0 + dw + 10}+{y}")
        else:
            self.geometry(f"+{max(0, (sw - w) // 2)}+{y}")

    def destroy(self):
        if getattr(self.dlg, "viewer", None) is self:
            self.dlg.viewer = None
        super().destroy()


def check_cond_ready(cond):
    """Avisa (ValueError) quando a condição de texto/variável ainda não foi preenchida."""
    kind = cond_kind(cond)
    if kind == "text":
        r = cond.get("region") or {}
        if r.get("w", 0) <= 0 or r.get("h", 0) <= 0 or not cond.get("text"):
            raise ValueError(tr("Escolha a região e o texto da condição (Editar condição)."))
    elif kind == "var" and not cond.get("name"):
        raise ValueError(tr("Escolha a variável da condição (Editar condição)."))


def open_cond_dialog(app, cond, parent=None, var_names=()):
    """Abre a janela certa para o tipo da condição. Devolve a condição nova ou None (cancelou)."""
    kind = cond_kind(cond)
    if kind == "text":
        need_ddocr(app, parent)
        return OcrRegionDialog(app, cond.get("region"), cond=cond, parent=parent).show()
    if kind == "var":
        return VarCondDialog(app, cond, var_names, parent=parent).show()
    return ImageCondDialog(app, cond, parent=parent).show()


class OcrRegionDialog(PrintShotMixin, Modal):
    """Região da tela para o OCR. Com cond (condição de texto): também o texto procurado e o "NÃO";
    devolve a condição. Sem cond (passo "ler texto da tela"): devolve só a região."""
    viewer_mode = "region"

    def __init__(self, app, region, cond=None, parent=None, digits=False, profile=""):
        self.is_cond = cond is not None
        self.digits = digits
        self.last = None                       # (imagem lida, texto) do último "Testar agora", para o Ensinar
        super().__init__(app, tr("Texto na tela (OCR)") if self.is_cond else
                         (tr("Ler números da tela (OCR)") if digits else tr("Ler texto da tela (OCR)")), parent=parent)
        r = normalize_region(region)
        if self.is_cond:
            profile = normalize_cond(cond).get("profile", "")
        b = self.body
        ttk.Label(b, justify="left", wraplength=560, text=(
            tr("Marque a região da tela onde o texto aparece: clique em \"Print em 3 s\", volte para o jogo e, no "
               "print, arraste um retângulo em volta do lugar do texto (com uma folga). A condição é verdadeira "
               "quando o texto procurado aparece dentro da região.") if self.is_cond else
            tr("Marque a região da tela de onde ler o texto (ex.: o número de vida ou de moedas): clique em "
               "\"Print em 3 s\", volte para o jogo e, no print, arraste um retângulo em volta do texto. O texto lido "
               "vai para a variável; numa condição de variável, a comparação com número usa o primeiro número "
               "do texto."))).grid(row=0, column=0, columnspan=2, sticky="w")
        rf = ttk.Frame(b)
        rf.grid(row=1, column=0, columnspan=2, sticky="w", pady=(10, 0))
        self.rv = {}
        for k, lbl, lo in (("x", "X:", -100000), ("y", "Y:", -100000), ("w", tr("Largura:"), 0), ("h", tr("Altura:"), 0)):
            ttk.Label(rf, text=lbl).pack(side="left", padx=(0 if k == "x" else 8, 2))
            self.rv[k] = tk.StringVar(value=str(r[k]))
            ttk.Spinbox(rf, textvariable=self.rv[k], from_=lo, to=100000, width=7,
                        command=self._redraw).pack(side="left")
        bb = ttk.Frame(b)
        bb.grid(row=2, column=0, columnspan=2, sticky="w", pady=(8, 0))
        self.shot_btn = ttk.Button(bb, text=tr("Print em 3 s"), command=self._print_later)
        self.shot_btn.pack(side="left")
        self.viewer = None
        self.test_btn = ttk.Button(bb, text=tr("Testar agora"), command=self._test)
        self.test_btn.pack(side="left", padx=6)
        self.teach_btn = ttk.Button(bb, text=tr("Leu errado? Ensinar"), command=self._teach, state="disabled")
        self.teach_btn.pack(side="left")
        pf = ttk.Frame(b)
        pf.grid(row=3, column=0, columnspan=2, sticky="w", pady=(10, 0))
        ttk.Label(pf, text=tr("Perfil do DDOCR:")).pack(side="left")
        self.prof_var = tk.StringVar()
        self.prof_cb = ttk.Combobox(pf, textvariable=self.prof_var, state="readonly", width=24)
        self.prof_cb.pack(side="left", padx=4)
        ttk.Button(pf, text=tr("Perfis"), command=self._profiles).pack(side="left", padx=4)
        self._fill_profiles(profile)
        row = 4
        if self.is_cond:
            c = normalize_cond(cond)
            ttk.Label(b, text=tr("Texto procurado:")).grid(row=row, column=0, sticky="w", pady=(12, 3))
            self.text_var = tk.StringVar(value=c["text"])
            te = ttk.Entry(b, textvariable=self.text_var, width=34)
            te.grid(row=row, column=1, sticky="w", pady=(12, 3))
            self.not_var = tk.BooleanVar(value=c["not"])
            ttk.Checkbutton(b, text=tr("Verdadeiro quando o texto NÃO estiver na região"),
                            variable=self.not_var).grid(row=row + 1, column=0, columnspan=2, sticky="w")
            ff = ttk.Frame(b)
            ff.grid(row=row + 2, column=0, columnspan=2, sticky="w", pady=(4, 0))
            ttk.Label(ff, text=tr("Aceitar parecido:")).pack(side="left")
            self.fuzzy_var = tk.StringVar(value=tr(FUZZY_LABELS[c.get("fuzzy", 0)]))
            ttk.Combobox(ff, textvariable=self.fuzzy_var, state="readonly", width=22,
                         values=[tr(x) for x in FUZZY_LABELS]).pack(side="left", padx=4)
            ttk.Label(ff, foreground=PAL["muted"], text=tr("(ex.: WA5TED conta como WASTED)")).pack(side="left")
            ttk.Label(b, foreground=PAL["muted"], text=tr("Não diferencia maiúsculas, acentos nem espaços. "
                                                     "Basta o texto aparecer dentro do que foi lido.")
                      ).grid(row=row + 3, column=0, columnspan=2, sticky="w")
            row += 4
        self.read_text = tk.StringVar(value=tr("Clique em \"Testar agora\" para ver o que o OCR lê na região."))
        self.result_lbl = tk.Label(b, textvariable=self.read_text, anchor="w", justify="left", padx=8, pady=4,
                                   wraplength=560, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        self.result_lbl.grid(row=row, column=0, columnspan=2, sticky="we", pady=(12, 0))
        self.add_buttons()
        OCR.warm_up()

    # usados pelo ScreenshotViewer (modo região)
    def region_now(self):
        try:
            return normalize_region({k: v.get() for k, v in self.rv.items()})
        except ValueError:
            return None

    def set_region(self, r):
        for k in ("x", "y", "w", "h"):
            self.rv[k].set(str(r[k]))
        self._redraw()

    def _redraw(self):
        if self.viewer is not None and self.viewer.winfo_exists():
            self.viewer.draw_marks()

    def _test(self):
        """Conta 3 s (tempo de voltar para o jogo), esconde todas as janelas do app e lê a região."""
        if not need_ddocr(self.app, self):
            return
        r = self.region_now()
        if not r or r["w"] <= 0 or r["h"] <= 0:
            messagebox.showinfo(APP_NAME, tr("Escolha a região primeiro (Print em 3 s, ou digite X, Y, largura e altura)."),
                                parent=self)
            return
        self._test_countdown(3, lambda hidden: self._test_read(r, hidden))

    def _profile(self):
        v = self.prof_var.get()
        return "" if v == tr("Padrão (automático)") else v

    def _fill_profiles(self, select=None):
        names = list_profiles()
        cur = self._profile() if select is None else select
        self.prof_cb.configure(values=[tr("Padrão (automático)")] + names)
        self.prof_var.set(cur if cur in names else tr("Padrão (automático)"))

    def _profiles(self):
        ProfilesDialog(self.app, parent=self, select=self._profile()).show()
        self._fill_profiles()

    def _teach(self):
        if not self.last:
            return
        name = TeachDialog(self.app, self.last[0], self.last[1] or "", self._profile(), parent=self).show()
        if name:
            self._fill_profiles(name)
            self.read_text.set(tr("Perfil \"{p}\" treinado. Clique em \"Testar agora\" para conferir.", p=name))
            self.result_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])

    def _test_read(self, r, wins):
        g = grab_region(r)
        got = OCR.read(*g, profile=self._profile(), digits=self.digits) if g else None
        if g is None:
            OCR.error = tr("não consegui ler essa região da tela")
        self.last = (g, got) if g else None
        self.teach_btn.configure(state="normal" if g else "disabled")
        restore_app_windows(wins, self)
        if got is None:
            self.read_text.set(tr("O OCR não funcionou: {e}", e=OCR.error or "?"))
            self.result_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
            return
        shown = " / ".join(got.split("\n")) if got.strip() else tr("(nada)")
        if not self.is_cond:
            self.read_text.set(tr("Lido agora: {t}", t=shown))
            self.result_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])
            return
        res, _ = eval_cond(self._cond(), ocr=lambda _r: got)
        self.read_text.set(tr("Lido agora: {t}", t=shown) + "\n" + (
            tr("Resultado: VERDADEIRO — entra no bloco") if res else tr("Resultado: FALSO — pula o bloco")))
        self.result_lbl.configure(bg=PAL["ok_bg"] if res else PAL["info_bg"], fg=PAL["ok_ink"] if res else PAL["info_ink"])

    def _cond(self):
        fz = next((i for i, x in enumerate(FUZZY_LABELS) if tr(x) == self.fuzzy_var.get()), 0)
        return normalize_cond({"kind": "text", "region": self.region_now() or {}, "text": self.text_var.get().strip(),
                               "not": self.not_var.get(), "profile": self._profile(), "fuzzy": fz})

    def apply(self):
        r = normalize_region({k: v.get() for k, v in self.rv.items()})
        if r["w"] <= 0 or r["h"] <= 0:
            raise ValueError(tr("Escolha a região (largura e altura maiores que 0)."))
        if not self.is_cond:
            return {"region": r, "profile": self._profile()}
        if not self.text_var.get().strip():
            raise ValueError(tr("Digite o texto procurado."))
        return self._cond()


def bgra_photo(master, w, h, raw, maxw=500, maxh=170):
    """Imagem BGRA para mostrar: (PhotoImage, escala). Amplia imagem pequena, reduz a grande."""
    rgb = bytearray(w * h * 3)
    rgb[0::3], rgb[1::3], rgb[2::3] = raw[2::4], raw[1::4], raw[0::4]
    img = tk.PhotoImage(master=master, data=b"P6 %d %d 255\n" % (w, h) + bytes(rgb), format="PPM")
    k = max(1, min(8, maxw // max(1, w), maxh // max(1, h)))
    if k > 1:
        return img.zoom(k), float(k)
    sub = max(1, math.ceil(max(w / maxw, h / maxh)))
    return (img.subsample(sub), 1.0 / sub) if sub > 1 else (img, 1.0)


def crop_bgra(W, H, raw, x, y, w, h):
    """Pedaço (x, y, w, h) de uma imagem BGRA de largura W; None se cair fora."""
    x0, y0, x1, y1 = max(0, x), max(0, y), min(W, x + w), min(H, y + h)
    if x1 <= x0 or y1 <= y0:
        return None
    return x1 - x0, y1 - y0, b"".join(raw[((y0 + j) * W + x0) * 4:((y0 + j) * W + x1) * 4] for j in range(y1 - y0))


def train_async(widget, prof, on_progress, on_done):
    """Treina o perfil numa thread (o Tesseract demora um pouco); avisa o progresso (0-100) e o fim."""
    state = {"p": (0, 1), "rep": None, "err": None, "done": False}
    stop = threading.Event()

    def work():
        try:
            state["rep"] = train_profile(prof, progress=lambda i, n: state.__setitem__("p", (i, n)), stop=stop)
        except Exception as e:
            state["err"] = e
            if not isinstance(e, ValueError):
                log_exception("treino do DDOCR")
        finally:
            state["done"] = True
    threading.Thread(target=work, name="ddocr-treino", daemon=True).start()

    def poll():
        if not widget.winfo_exists():
            stop.set()
            return
        if state["done"]:
            on_done(state["rep"], state["err"])
            return
        i, n = state["p"]
        on_progress(int(100 * i / max(1, n)))
        widget.after(150, poll)
    widget.after(150, poll)
    return stop


def training_report(rep):
    if not rep:
        return ""
    letters = rep.get("font") or tr("nenhuma (as letras não ficaram separadas)")
    return tr("Amostras: {n}. Lidas certas antes do treino: {b} de {n}; agora: {a} de {n}.\n"
              "Jeito de ler escolhido: {prep}.\nLetras da fonte do jogo: {f}",
              n=rep["n"], b=rep["before"], a=rep["after"], prep=rep["prep"], f=letters)


LINE_MARK = ";/;"


def to_marked(text):
    """Texto com quebras de linha -> uma linha só, com ;/; onde pula linha."""
    return f" {LINE_MARK} ".join(l.strip() for l in str(text or "").split("\n") if l.strip())


def from_marked(text):
    """;/; (ou Enter) -> quebra de linha."""
    parts = re.split(re.escape(LINE_MARK) + r"|\n", str(text or ""))
    return "\n".join(" ".join(p.split()) for p in parts if p.strip())


def diff_runs(a, b):
    """[(trecho, tipo)]: tipo "" = igual, "del" = apagado, "ins" = novo/corrigido (letra a letra)."""
    import difflib
    out = []
    for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
        if op == "equal":
            out.append((a[i1:i2], ""))
        else:
            if i2 > i1:
                out.append((a[i1:i2], "del"))
            if j2 > j1:
                out.append((b[j1:j2], "ins"))
    return out


def text_box(parent, height=2, width=62, readonly=False):
    """Caixa de texto que quebra linha (o cursor nunca some na beirada, como num campo de uma linha)."""
    t = tk.Text(parent, height=height, width=width, wrap="word", font=("Segoe UI", 10), relief="flat",
                padx=6, pady=4, highlightthickness=1, highlightbackground=PAL["line"],
                highlightcolor=PAL["primary"], bg=PAL["panel"] if readonly else PAL["field"], fg=PAL["ink"],
                insertbackground=PAL["ink"], selectbackground=PAL["primary"], selectforeground=PAL["on_primary"],
                undo=not readonly, takefocus=0 if readonly else 1)
    if readonly:
        t.configure(state="disabled", cursor="arrow")
    return t


class TeachDialog(Modal):
    """Ensinar o DDOCR: a imagem lida + o texto certo viram uma amostra do perfil do jogo, e o perfil é
    treinado de novo. O que o usuário apaga do texto lido vira "não é texto". show() devolve o perfil."""

    def __init__(self, app, grab, read_text, profile="", parent=None):
        super().__init__(app, tr("Ensinar o DDOCR"), parent=parent)
        self.grab = grab
        self.read_raw = read_text or ""
        self.read_marked = to_marked(self.read_raw)
        self.color = None
        self.running = False
        self.done = None
        self.stop = None
        w, h, raw = grab
        old = load_profile(profile)
        if old and old.get("color"):
            self.color = old["color"]
        b = self.body
        ttk.Label(b, justify="left", wraplength=560, text=tr(
            "Escreva o texto certo desta imagem. {m} pula linha (o Enter também põe). Apague o que não é texto "
            "(ícones e desenhos do jogo lidos como letras): o DDOCR aprende a ignorar. Se o texto tem uma cor só "
            "dele, clique numa letra da imagem para escolher essa cor (ajuda muito em jogo).", m=LINE_MARK)
                  ).grid(row=0, column=0, columnspan=3, sticky="w")
        self.photo, self.k = bgra_photo(self, w, h, raw, 560, 170)
        cv = tk.Canvas(b, width=self.photo.width(), height=self.photo.height(), highlightthickness=1,
                       highlightbackground=PAL["line"], bg=PAL["panel"], cursor="crosshair")
        cv.create_image(0, 0, anchor="nw", image=self.photo)
        cv.grid(row=1, column=0, columnspan=3, sticky="w", pady=(10, 6))
        cv.bind("<Button-1>", self._pick)
        ttk.Label(b, text=tr("O DDOCR leu:")).grid(row=2, column=0, sticky="nw", pady=3)
        ttk.Label(b, text=self.read_marked or tr("(nada)"), foreground=PAL["ink2"], wraplength=440,
                  justify="left").grid(row=2, column=1, columnspan=2, sticky="w", pady=3)
        ttk.Label(b, text=tr("Texto certo:")).grid(row=3, column=0, sticky="nw", pady=3)
        self.text = text_box(b)
        self.text.grid(row=3, column=1, columnspan=2, sticky="w", pady=3)
        self.text.insert("1.0", self.read_marked)
        self.text.edit_reset()
        self.text.bind("<Return>", self._line_jump)
        self.text.bind("<KP_Enter>", self._line_jump)
        self.text.bind("<Tab>", lambda e: (e.widget.tk_focusNext().focus_set(), "break")[1])
        self.text.bind("<<Modified>>", self._modified)
        ttk.Label(b, text=tr("Texto real:")).grid(row=4, column=0, sticky="nw", pady=3)
        self.diff = text_box(b, readonly=True)
        self.diff.grid(row=4, column=1, columnspan=2, sticky="w", pady=3)
        self.diff.tag_configure("del", overstrike=True, background=PAL["bad_bg"], foreground=PAL["bad_ink"])
        self.diff.tag_configure("ins", background=PAL["ok_bg"], foreground=PAL["ok_ink"])
        ttk.Label(b, text=tr("riscado = apagado (o DDOCR aprende que não é texto); verde = corrigido"),
                  foreground=PAL["muted"]).grid(row=5, column=1, columnspan=2, sticky="w")
        ttk.Label(b, text=tr("Perfil do jogo:")).grid(row=6, column=0, sticky="w", pady=(8, 3))
        names = list_profiles()
        self.prof_var = tk.StringVar(value=profile or (names[0] if names else tr("Meu jogo")))
        ttk.Combobox(b, textvariable=self.prof_var, values=names, width=26).grid(row=6, column=1, columnspan=2,
                                                                               sticky="w", pady=(8, 3))
        ttk.Label(b, text=tr("Cor do texto:")).grid(row=7, column=0, sticky="w", pady=3)
        cf = ttk.Frame(b)
        cf.grid(row=7, column=1, columnspan=2, sticky="w")
        self.swatch = tk.Label(cf, width=3, relief="solid", borderwidth=1)
        self.swatch.pack(side="left")
        self.color_text = tk.StringVar()
        ttk.Label(cf, textvariable=self.color_text).pack(side="left", padx=6)
        ttk.Button(cf, text=tr("Limpar cor"), command=lambda: self._set_color(None)).pack(side="left")
        self._set_color(self.color)
        self.status = tk.StringVar(value=tr("Uma amostra já ajuda; 3 a 5 amostras com textos diferentes "
                                            "ensinam mais letras da fonte do jogo."))
        self.status_lbl = tk.Label(b, textvariable=self.status, anchor="w", justify="left", wraplength=560, padx=8,
                                   pady=4, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        self.status_lbl.grid(row=8, column=0, columnspan=3, sticky="we", pady=(10, 0))
        bf = ttk.Frame(self, padding=(14, 0, 14, 14))
        bf.pack(fill="x")
        self.cancel_btn = ttk.Button(bf, text=tr("Cancelar"), command=self.cancel)
        self.cancel_btn.pack(side="right")
        self.ok_btn = ttk.Button(bf, text=tr("Ensinar e treinar"), command=self.ok)
        self.ok_btn.pack(side="right", padx=(0, 8))
        self.bind("<Control-Return>", lambda e: self.ok())
        self._show_diff()
        self.text.focus_set()
        self.text.mark_set("insert", "end-1c")

    def typed(self):
        return " ".join(self.text.get("1.0", "end-1c").replace("\n", f" {LINE_MARK} ").split(" ")).strip()

    def _line_jump(self, e):
        self.text.insert("insert", f" {LINE_MARK} ")
        return "break"

    def _modified(self, e=None):
        if self.text.edit_modified():
            self.text.edit_modified(False)
            self._show_diff()

    def _show_diff(self):
        d = self.diff
        d.configure(state="normal")
        d.delete("1.0", "end")
        for part, kind in diff_runs(self.read_marked, " ".join(self.typed().split())):
            d.insert("end", part, (kind,) if kind else ())
        d.configure(state="disabled")

    def _set_color(self, col):
        self.color = col
        self.swatch.configure(bg=col or PAL["panel"])
        self.color_text.set(col or tr("nenhuma (o DDOCR procura sozinho)"))

    def _pick(self, e):
        w, h, raw = self.grab
        x, y = int(e.x / self.k), int(e.y / self.k)
        if 0 <= x < w and 0 <= y < h:
            o = (y * w + x) * 4
            self._set_color(rgb_hex((raw[o + 2], raw[o + 1], raw[o])))

    def ok(self):
        if self.running:
            return
        if self.done is not None:
            self.result = self.done
            self.destroy()
            return
        text = from_marked(self.typed())
        name = normalize_profile_name(self.prof_var.get())
        if not text:
            messagebox.showerror(APP_NAME, tr("Digite o texto certo da imagem."), parent=self)
            return
        if not name or name == tr("Padrão (automático)"):
            messagebox.showerror(APP_NAME, tr("Dê um nome ao perfil do jogo (ex.: o nome do jogo)."), parent=self)
            return
        old = load_profile(name)
        prof = copy.deepcopy(old) if old else new_profile(name)
        prof["color"] = self.color
        try:
            add_sample(prof, *self.grab, text, read=self.read_raw)
        except OSError as e:
            messagebox.showerror(APP_NAME, tr("Não consegui guardar a amostra: {e}", e=e), parent=self)
            return
        self.running = True
        self.ok_btn.configure(state="disabled")
        self.status.set(tr("Treinando: 0%"))
        self.stop = train_async(self, prof, lambda p: self.status.set(tr("Treinando: {p}%", p=p)),
                                lambda rep, err: self._done(prof, rep, err))

    def _done(self, prof, rep, err):
        self.running = False
        if err is not None:
            self.status.set(tr("O treino não deu certo: {e}", e=err))
            self.status_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
            self.ok_btn.configure(state="normal")
            return
        save_profile(prof)
        self.done = prof["name"]
        self.status.set(tr("Treino pronto.") + " " + training_report(rep))
        self.status_lbl.configure(bg=PAL["ok_bg"], fg=PAL["ok_ink"])
        self.ok_btn.configure(state="normal", text=tr("Fechar"))
        self.cancel_btn.pack_forget()

    def cancel(self):
        if self.stop is not None:
            self.stop.set()
        self.result = self.done
        self.destroy()


class PickDialog(Modal):
    """Pegar só uma parte do texto lido: o usuário marca com ;(; e ;); o que vai para a variável; as palavras
    ao redor viram o guia (ex.: "Reward: * gold"). show() devolve a regra ("" = o texto todo) ou None."""

    def __init__(self, app, read_text, pattern="", roman_var=None, parent=None):
        super().__init__(app, tr("Escolher a parte do texto"), parent=parent)
        self.read = (read_text or "").replace("\r", "").strip()
        self.roman_var = roman_var if roman_var is not None else tk.BooleanVar(value=False)
        self.rule = None
        b = self.body
        ttk.Label(b, justify="left", wraplength=580, text=tr(
            "Marque o que vai para a variável: {a} antes e {b} depois da parte que você quer (ou selecione a parte "
            "com o mouse e clique em \"Marcar a seleção\"). As palavras ao lado da parte viram o guia, então o "
            "valor pode mudar no jogo (ex.: Gold: 350 e depois Gold: 1200). {m} é onde pula linha.",
            a=PICK_OPEN, b=PICK_CLOSE, m=LINE_MARK)).grid(row=0, column=0, columnspan=2, sticky="w")
        ttk.Label(b, text=tr("Texto lido:")).grid(row=1, column=0, sticky="nw", pady=(10, 3))
        ttk.Label(b, text=to_marked(self.read) or tr("(nada)"), foreground=PAL["ink2"], wraplength=440,
                  justify="left").grid(row=1, column=1, sticky="w", pady=(10, 3))
        ttk.Label(b, text=tr("Variável desejada:")).grid(row=2, column=0, sticky="nw", pady=3)
        self.text = text_box(b, height=3)
        self.text.grid(row=2, column=1, sticky="w", pady=3)
        self.text.insert("1.0", marked_from_pick(self.read, pattern))
        self.text.edit_reset()
        self.text.edit_modified(False)
        for k in ("<Return>", "<KP_Enter>"):
            self.text.bind(k, lambda e: "break")
        self.text.bind("<Tab>", lambda e: (e.widget.tk_focusNext().focus_set(), "break")[1])
        self.text.bind("<<Modified>>", self._modified)
        mr = ttk.Frame(b)
        mr.grid(row=3, column=1, sticky="w", pady=(2, 0))
        ttk.Button(mr, text=tr("Marcar a seleção"), command=self._mark_sel).pack(side="left")
        ttk.Button(mr, text=tr("Texto todo"), command=self._mark_all).pack(side="left", padx=6)
        ttk.Label(b, text=tr("Valor da variável:")).grid(row=4, column=0, sticky="nw", pady=(10, 3))
        self.view = text_box(b, height=3, readonly=True)
        self.view.grid(row=4, column=1, sticky="w", pady=(10, 3))
        self.view.tag_configure("out", overstrike=True, background=PAL["bad_bg"], foreground=PAL["bad_ink"])
        self.view.tag_configure("keep", background=PAL["ok_bg"], foreground=PAL["ok_ink"])
        ttk.Label(b, text=tr("riscado = fica de fora; verde = vai para a variável"),
                  foreground=PAL["muted"]).grid(row=5, column=1, sticky="w")
        ttk.Checkbutton(b, text=tr("Romanos viram número (II = 2)"), variable=self.roman_var,
                        command=self._refresh).grid(row=6, column=1, sticky="w", pady=(8, 0))
        self.status = tk.StringVar()
        self.status_lbl = tk.Label(b, textvariable=self.status, anchor="w", justify="left", wraplength=580, padx=8,
                                   pady=4, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        self.status_lbl.grid(row=7, column=0, columnspan=2, sticky="we", pady=(10, 0))
        bf = ttk.Frame(self, padding=(14, 0, 14, 14))
        bf.pack(fill="x")
        ttk.Button(bf, text=tr("Cancelar"), command=self.cancel).pack(side="right")
        self.ok_btn = ttk.Button(bf, text=tr("Usar esta parte"), command=self.ok)
        self.ok_btn.pack(side="right", padx=(0, 8))
        self.bind("<Control-Return>", lambda e: self.ok())
        self._refresh()
        self.text.focus_set()

    def marked(self):
        return self.text.get("1.0", "end-1c").replace("\n", " ")

    def _set_marked(self, m):
        self.text.delete("1.0", "end")
        self.text.insert("1.0", m)
        self._refresh()

    def _modified(self, e=None):
        if self.text.edit_modified():
            self.text.edit_modified(False)
            self._refresh()

    def _mark_sel(self):
        full = self.text.get("1.0", "end-1c")
        try:
            a = len(self.text.get("1.0", "sel.first"))
            z = len(self.text.get("1.0", "sel.last"))
        except tk.TclError:
            self.status.set(tr("Selecione com o mouse a parte que vai para a variável."))
            self.status_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
            return
        for mk in (PICK_OPEN, PICK_CLOSE):               # tira as marcas antigas, sem perder a seleção
            i = full.find(mk)
            while i >= 0:
                full = full[:i] + full[i + len(mk):]
                a -= max(0, min(len(mk), a - i))
                z -= max(0, min(len(mk), z - i))
                i = full.find(mk)
        while a < z and full[a].isspace():
            a += 1
        while z > a and full[z - 1].isspace():
            z -= 1
        if a >= z:
            return
        self._set_marked(full[:a] + PICK_OPEN + full[a:z] + PICK_CLOSE + full[z:])

    def _mark_all(self):
        self._set_marked(marked_from_pick(self.read, ""))

    def _refresh(self):
        m = self.marked()
        rule, err = pick_from_marked(m, self.read)
        v = self.view
        v.configure(state="normal")
        v.delete("1.0", "end")
        if m.count(PICK_OPEN) == 1 and m.count(PICK_CLOSE) == 1 and m.index(PICK_OPEN) < m.index(PICK_CLOSE):
            a, z = m.index(PICK_OPEN), m.index(PICK_CLOSE)
            v.insert("end", m[:a], ("out",))
            v.insert("end", m[a + len(PICK_OPEN):z], ("keep",))
            v.insert("end", m[z + len(PICK_CLOSE):], ("out",))
        else:
            v.insert("end", m)
        v.configure(state="disabled")
        self.rule = rule
        if err:
            self.status.set(err)
            self.status_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
            self.ok_btn.configure(state="disabled")
            return
        self.ok_btn.configure(state="normal")
        got = pick_text(self.read, rule, self.roman_var.get())
        msg = tr("Regra: {r}", r=pick_summary(rule)) + "\n" + tr("A variável recebe: {v}", v=got or tr("(nada)"))
        inner = " ".join(from_marked(m[m.index(PICK_OPEN) + len(PICK_OPEN):m.index(PICK_CLOSE)]).split()) if rule else ""
        if rule and pick_text(self.read, rule) != inner:
            msg += "\n" + tr("Atenção: com essa regra o DDOCR pega outra coisa do texto lido. Deixe o texto igual "
                             "ao lido e mexa só nas marcas.")
            self.status_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
        else:
            self.status_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])
        self.status.set(msg)

    def ok(self):
        if self.rule is None:
            return
        self.result = self.rule
        self.destroy()


def need_ddocr(app, parent=None, text=True):
    """Antes de ler a tela: se falta o DDOCR (ou o idioma do app, para texto), mostra o aviso de download.
    Devolve True se dá para ler."""
    base, langs = ddocr_status()
    if base and (not text or OCR.language in langs):
        return True
    DdocrDownloadDialog(app, parent=parent).show()
    base, langs = ddocr_status()
    return base and (not text or OCR.language in langs)


class DdocrDownloadDialog(Modal):
    """Aviso "precisa da extensão DDOCR": idiomas para marcar (inglês primeiro), tamanho e download.
    debug=True mostra o aviso como se nada estivesse instalado (e não baixa nada)."""

    def __init__(self, app, parent=None, debug=False):
        super().__init__(app, tr("Extensão DDOCR"), parent=parent)
        self.debug = debug
        base, have = ddocr_status()
        self.base_ok, self.have = (False, set()) if debug else (base, have)
        self.sizes = ddocr_sizes()
        self.busy = False
        self.stop = threading.Event()
        self.prog = None
        b = self.body
        ttk.Label(b, wraplength=440, justify="left", text=tr(
            "Para ler isso você precisa da extensão DDOCR (lê texto, números, ícones e barras de vida na tela)."
            if not self.base_ok else "Para ler texto neste idioma o DDOCR precisa do pacote do idioma.")
                  ).grid(row=0, column=0, columnspan=2, sticky="w")
        lr = ttk.Frame(b)
        lr.grid(row=1, column=0, columnspan=2, sticky="w", pady=(12, 0))
        ttk.Label(lr, text=tr("Idiomas:")).pack(side="left", anchor="n", padx=(0, 10))
        lf = ttk.Frame(lr)
        lf.pack(side="left")
        want = OCR_LANGS.get(LANG, "eng")
        self.lang_vars = {}
        for code, name in DDOCR_LANGS:
            inst = code in self.have
            v = tk.BooleanVar(value=inst or code == want)
            cb = ttk.Checkbutton(lf, variable=v, command=self._update, text=(
                tr("{n} (já instalado)", n=tr(name)) if inst else f"{tr(name)}  (~{fmt_mb(self.sizes.get(code, 0))})"))
            if inst:
                cb.state(["disabled"])
            cb.pack(anchor="w", pady=1)
            self.lang_vars[code] = (v, inst)
        self.total = tk.StringVar()
        ttk.Label(b, textvariable=self.total, foreground=PAL["ink2"], wraplength=440, justify="left").grid(
            row=2, column=0, columnspan=2, sticky="w", pady=(10, 0))
        ttk.Label(b, text=tr("Obrigado ao Tesseract OCR (código aberto, Apache-2.0) e aos seus colaboradores: o DDOCR "
                             "lê a tela com ele."), foreground=PAL["muted"], wraplength=440, justify="left").grid(
            row=6, column=0, columnspan=2, sticky="w", pady=(10, 0))
        ttk.Label(b, text=tr("Deseja fazer o download?"), font=("Segoe UI Semibold", 10)).grid(
            row=3, column=0, columnspan=2, sticky="w", pady=(10, 0))
        self.bar = ttk.Progressbar(b, length=440, maximum=1000)
        self.status = tk.StringVar()
        self.status_lbl = tk.Label(b, textvariable=self.status, anchor="w", justify="left", wraplength=440, padx=8,
                                   pady=4, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        bf = ttk.Frame(self, padding=(14, 0, 14, 14))
        bf.pack(fill="x")
        self.no_btn = ttk.Button(bf, text=tr("Agora não"), command=self.cancel)
        self.no_btn.pack(side="right")
        self.ok_btn = ttk.Button(bf, text=tr("Baixar"), command=self.ok)
        self.ok_btn.pack(side="right", padx=(0, 8))
        self._update()

    def packages(self):
        out = [] if self.base_ok else ["base"]
        return out + [c for c, (v, inst) in self.lang_vars.items() if v.get() and not inst]

    def _update(self):
        pk = self.packages()
        if not pk:
            self.total.set(tr("Marque pelo menos um idioma."))
            self.ok_btn.configure(state="disabled")
            return
        self.ok_btn.configure(state="normal")
        self.total.set(tr("Download: ~{t}. O DDOCR fica na pasta ddocr, ao lado do DDMRecorder.",
                          t=fmt_mb(sum(self.sizes.get(p, 0) for p in pk))))

    def _say(self, msg, kind="info"):
        bg, fg = {"info": (PAL["info_bg"], PAL["info_ink"]), "bad": (PAL["bad_bg"], PAL["bad_ink"]),
                  "ok": (PAL["ok_bg"], PAL["ok_ink"])}[kind]
        self.status.set(msg)
        self.status_lbl.configure(bg=bg, fg=fg)
        self.status_lbl.grid(row=5, column=0, columnspan=2, sticky="we", pady=(10, 0))

    def ok(self):
        if self.busy:
            return
        if self.result:
            self.destroy()
            return
        if not DDOCR_URL:
            self._say(tr("O download ainda não está disponível: falta o endereço do DDOCR no GitHub. Por enquanto, "
                         "copie a pasta ddocr para o lado do DDMRecorder.exe.") + ("  (debug)" if self.debug else ""),
                      "bad")
            return
        if self.debug:
            self._say(tr("Modo debug: nada foi baixado."), "info")
            return
        pk = self.packages()
        self.busy = True
        self.ok_btn.configure(state="disabled")
        self.bar.grid(row=4, column=0, columnspan=2, sticky="we", pady=(10, 0))
        self.prog = {"done": 0, "total": max(1, sum(self.sizes.get(p, 0) for p in pk)), "end": None}
        threading.Thread(target=self._worker, args=(pk,), name="ddocr-download", daemon=True).start()
        self._poll()

    def _worker(self, pk):
        tmp = None
        try:
            os.makedirs(OCR_DIR, exist_ok=True)
            for p in pk:
                url = f"{DDOCR_URL.rstrip('/')}/ddocr-{p}.zip"
                tmp = os.path.join(OCR_DIR, f"_downloading-{p}.zip")
                sha = hashlib.sha256()
                req = urllib.request.Request(url, headers={"User-Agent": f"{APP_NAME}/{APP_VERSION}"})
                with urllib.request.urlopen(req, timeout=30) as r, open(tmp, "wb") as f:
                    while True:
                        if self.stop.is_set():
                            raise InterruptedError
                        chunk = r.read(256 * 1024)
                        if not chunk:
                            break
                        f.write(chunk)
                        sha.update(chunk)
                        self.prog["done"] += len(chunk)
                if sha.hexdigest() != DDOCR_SHA256.get(p):   # arquivo corrompido ou trocado: não instala
                    raise ValueError(tr("O arquivo baixado é diferente do publicado (ddocr-{p}.zip). Nada foi instalado. Tente de novo mais tarde.", p=p))
                extract_zip_safe(tmp, OCR_DIR)
                os.remove(tmp)
                tmp = None
            self.prog["end"] = ("ok", None)
        except InterruptedError:
            self.prog["end"] = ("stop", None)
        except Exception as e:
            log_exception("baixar DDOCR")
            self.prog["end"] = ("err", e)
        finally:
            if tmp and os.path.exists(tmp):
                try:
                    os.remove(tmp)
                except OSError:
                    pass

    def _poll(self):
        if not self.winfo_exists():
            return
        p = self.prog
        self.bar.configure(value=min(1000, 1000 * p["done"] // p["total"]))
        if p["end"] is None:
            self._say(tr("Baixando: {d} de ~{t}", d=fmt_mb(p["done"]), t=fmt_mb(p["total"])))
            self.after(150, self._poll)
            return
        self.busy = False
        kind, err = p["end"]
        if kind == "ok":
            ddocr_paths()
            self.result = True
            self._say(tr("DDOCR instalado. Já dá para ler a tela."), "ok")
            self.ok_btn.configure(state="normal", text=tr("Fechar"))
            self.no_btn.pack_forget()
        elif kind == "err":
            self._say(tr("O download não deu certo: {e}", e=err), "bad")
            self.ok_btn.configure(state="normal")

    def cancel(self):
        self.stop.set()
        super().cancel()


class ProfilesDialog(PrintShotMixin, Modal):
    """Perfis do DDOCR: amostras (e Adicionar amostra), cor do texto, palavras do jogo, treinar de novo,
    novo e excluir."""
    viewer_mode = "region"

    def __init__(self, app, parent=None, select=""):
        super().__init__(app, tr("Perfis do DDOCR"), parent=parent)
        self.prof = None
        self.running = False
        self.viewer = None
        self._region = None
        self.shot_label = tr("Adicionar amostra (print em 3 s)")
        b = self.body
        ttk.Label(b, justify="left", wraplength=640, text=tr(
            "Cada perfil guarda o que você ensinou ao DDOCR sobre um jogo: as amostras (print + texto certo), "
            "o jeito de ler que acerta, a fonte do jogo e as palavras do jogo. Escolha o perfil na condição de "
            "texto ou no passo de ler variável. Para pôr amostras: Testar agora e depois \"Leu errado? Ensinar\".")
                  ).grid(row=0, column=0, columnspan=2, sticky="w")
        left = ttk.Frame(b)
        left.grid(row=1, column=0, sticky="ns", pady=(10, 0))
        self.lst = tk.Listbox(left, height=13, width=22, exportselection=False, activestyle="none",
                              bg=PAL["field"], fg=PAL["ink"], selectbackground=PAL["primary"],
                              selectforeground=PAL["on_primary"], highlightthickness=1,
                              highlightbackground=PAL["line"], relief="flat")
        self.lst.pack(fill="y", expand=True)
        self.lst.bind("<<ListboxSelect>>", lambda e: self._select())
        lb = ttk.Frame(left)
        lb.pack(fill="x", pady=(6, 0))
        ttk.Button(lb, text=tr("Novo"), command=self._new).pack(side="left")
        ttk.Button(lb, text=tr("Excluir"), command=self._delete).pack(side="left", padx=4)
        right = ttk.Frame(b)
        right.grid(row=1, column=1, sticky="nsew", padx=(14, 0), pady=(10, 0))
        self.info = tk.StringVar()
        self.info_lbl = tk.Label(right, textvariable=self.info, anchor="w", justify="left", wraplength=460, padx=8,
                                 pady=4, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        self.info_lbl.pack(fill="x")
        self.tree = ttk.Treeview(right, columns=("t",), show="headings", height=5, selectmode="extended")
        self.tree.heading("t", text=tr("Amostras: texto certo"), anchor="w")
        self.tree.column("t", width=440)
        self.tree.pack(fill="x", pady=(8, 0))
        sb = ttk.Frame(right)
        sb.pack(fill="x", pady=(6, 0))
        self.shot_btn = ttk.Button(sb, text=self.shot_label, command=self._add_sample)
        self.shot_btn.pack(side="left")
        ttk.Button(sb, text=tr("Tirar amostra"), command=self._remove_samples).pack(side="left", padx=4)
        self.train_btn = ttk.Button(sb, text=tr("Treinar de novo"), command=self._train)
        self.train_btn.pack(side="left", padx=4)
        cf = ttk.Frame(right)
        cf.pack(fill="x", pady=(10, 0))
        ttk.Label(cf, text=tr("Cor do texto:")).pack(side="left")
        self.swatch = tk.Label(cf, width=3, relief="solid", borderwidth=1)
        self.swatch.pack(side="left", padx=6)
        self.color_text = tk.StringVar()
        ttk.Label(cf, textvariable=self.color_text).pack(side="left")
        ttk.Button(cf, text=tr("Limpar cor"), command=self._clear_color).pack(side="left", padx=8)
        ttk.Label(right, text=tr("Palavras do jogo (uma por linha; leituras parecidas viram estas palavras):")
                  ).pack(anchor="w", pady=(10, 2))
        self.words = tk.Text(right, height=5, width=50, wrap="none", bg=PAL["field"], fg=PAL["ink"],
                             insertbackground=PAL["ink"], relief="flat", highlightthickness=1,
                             highlightbackground=PAL["line"], font=("Segoe UI", 9))
        self.words.pack(fill="x")
        bf = ttk.Frame(self, padding=(14, 0, 14, 14))
        bf.pack(fill="x")
        ttk.Button(bf, text=tr("Fechar"), command=self.cancel).pack(side="right")
        self._fill(select)

    def _fill(self, select=""):
        self.names = list_profiles()
        self.lst.delete(0, "end")
        for n in self.names:
            self.lst.insert("end", n)
        if self.names:
            i = self.names.index(select) if select in self.names else 0
            self.lst.selection_set(i)
        self._select()

    def _save_words(self):
        if self.prof is None:
            return
        words = [" ".join(l.split()) for l in self.words.get("1.0", "end").splitlines() if l.strip()]
        if words != list(self.prof.get("words") or []):
            self.prof["words"] = words[:500]
            save_profile(self.prof)

    def _select(self):
        self._save_words()
        sel = self.lst.curselection()
        self.prof = copy.deepcopy(load_profile(self.names[sel[0]])) if sel else None
        self.tree.delete(*self.tree.get_children())
        self.words.delete("1.0", "end")
        p = self.prof
        if p is None:
            self.info.set(tr("Nenhum perfil ainda. Crie um com Novo, ou ensine pelo \"Leu errado? Ensinar\"."))
            self.swatch.configure(bg=PAL["panel"])
            self.color_text.set("")
            return
        for i, smp in enumerate(p.get("samples") or []):
            self.tree.insert("", "end", iid=str(i), values=(to_marked(smp["text"]),))
        self.words.insert("1.0", "\n".join(p.get("words") or []))
        self.swatch.configure(bg=p.get("color") or PAL["panel"])
        self.color_text.set(p.get("color") or tr("nenhuma (o DDOCR procura sozinho)"))
        self._show_report()

    def _show_report(self):
        p = self.prof
        rep = p.get("report")
        self.info.set(training_report(rep) if rep else tr("Ainda não treinado ({n} amostra(s)).", n=len(p.get("samples") or [])))
        self.info_lbl.configure(bg=PAL["chip_bg"], fg=PAL["ink2"])

    def _new(self):
        name = simple_text_ask(self, tr("Novo perfil"), tr("Nome do perfil (ex.: o nome do jogo):"))
        name = normalize_profile_name(name)
        if not name:
            return
        if name in self.names or name == tr("Padrão (automático)"):
            messagebox.showerror(APP_NAME, tr("Já existe um perfil com esse nome."), parent=self)
            return
        save_profile(new_profile(name))
        self._fill(name)

    def _delete(self):
        p = self.prof
        if p is None:
            return
        if not messagebox.askyesno(APP_NAME, tr("Excluir o perfil \"{p}\"? Ele vai para ddocr\\profiles\\trash (dá para "
                                                 "recuperar). Condições que usam esse perfil passam a ler no Padrão.",
                                                 p=p["name"]), parent=self):
            return
        trash = os.path.join(PROFILES_DIR, "trash")
        os.makedirs(trash, exist_ok=True)
        stamp = datetime.now().strftime("%Y%m%d_%H%M%S")
        slug = profile_slug(p["name"])
        for src in (profile_path(p["name"]), sample_dir(p)):
            if os.path.exists(src):
                base, ext = os.path.splitext(os.path.basename(src))
                os.replace(src, os.path.join(trash, f"{base}__excluido_{stamp}{ext}"))
        _PROFILE_CACHE.pop(profile_path(p["name"]), None)
        self.prof = None
        self._fill()

    def _remove_samples(self):
        p = self.prof
        sel = sorted((int(i) for i in self.tree.selection()), reverse=True)
        if p is None or not sel:
            return
        for i in sel:
            smp = p["samples"].pop(i)
            try:
                os.remove(os.path.join(sample_dir(p), smp["file"]))
            except OSError:
                pass
        p["report"] = None
        save_profile(p)
        self._select_keep()

    # Adicionar amostra: print da tela, arrastar a região do texto, Ensinar
    def _add_sample(self):
        if self.prof is None:
            messagebox.showinfo(APP_NAME, tr("Crie ou escolha um perfil primeiro."), parent=self)
            return
        self._save_words()
        self._region = None
        self._print_later()

    def region_now(self):
        return self._region

    def set_region(self, r):
        self._region = r
        self.after(50, lambda: self._teach_region(r))     # depois que o print termina o arrasto

    def _teach_region(self, r):
        v = self.viewer
        if v is None or not v.winfo_exists() or self.prof is None:
            return
        crop = crop_bgra(v.W, v.H, v.raw, r["x"] - v.vx, r["y"] - v.vy, r["w"], r["h"])
        v.destroy()
        self.viewer = None
        if not crop:
            return
        cur = self.prof["name"]
        read = OCR.read(*crop, profile=cur)
        name = TeachDialog(self.app, crop, read or "", cur, parent=self).show()
        _PROFILE_CACHE.clear()
        self.prof = None
        self._fill(name or cur)

    def _select_keep(self):
        self._save_words()
        name = self.prof["name"] if self.prof else ""
        self.prof = None
        self._fill(name)

    def _clear_color(self):
        if self.prof is not None:
            self.prof["color"] = None
            save_profile(self.prof)
            self._select_keep()

    def _train(self):
        p = self.prof
        if p is None or self.running:
            return
        self._save_words()
        self.running = True
        self.train_btn.configure(state="disabled")
        train_async(self, p, lambda pc: self.info.set(tr("Treinando: {p}%", p=pc)), self._trained)

    def _trained(self, rep, err):
        self.running = False
        self.train_btn.configure(state="normal")
        if err is not None:
            self.info.set(tr("O treino não deu certo: {e}", e=err))
            self.info_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
            return
        save_profile(self.prof)
        self._select_keep()

    def cancel(self):
        if self.running:
            return
        self._save_words()
        super().cancel()


def simple_text_ask(parent, title, prompt, value=""):
    """Caixinha de texto simples (Tk não tem uma com o visual do app)."""
    top = tk.Toplevel(parent)
    top.withdraw()
    top.title(title)
    top.transient(parent)
    top.resizable(False, False)
    top.configure(bg=PAL["bg"])
    res = {"v": None}
    f = ttk.Frame(top, padding=14)
    f.pack(fill="both")
    ttk.Label(f, text=prompt).pack(anchor="w")
    var = tk.StringVar(value=value)
    e = ttk.Entry(f, textvariable=var, width=34)
    e.pack(anchor="w", pady=(6, 10))
    bf = ttk.Frame(f)
    bf.pack(fill="x")

    def done(ok):
        res["v"] = var.get() if ok else None
        top.destroy()
    ttk.Button(bf, text=tr("Cancelar"), command=lambda: done(False)).pack(side="right")
    ttk.Button(bf, text="OK", command=lambda: done(True)).pack(side="right", padx=(0, 8))
    top.bind("<Return>", lambda ev: done(True))
    top.bind("<Escape>", lambda ev: done(False))
    top.update_idletasks()
    top.geometry(f"+{parent.winfo_rootx() + 60}+{parent.winfo_rooty() + 60}")
    top.deiconify()
    e.focus_set()
    top.grab_set()
    top.wait_window()
    try:
        parent.grab_set()
    except tk.TclError:
        pass
    return res["v"]


class LookDialog(PrintShotMixin, Modal):
    """Ler ícones (ex.: corações: cheios/total) ou uma barra (ex.: vida em %) da tela. Região pelo print;
    cores clicando na imagem da região."""
    viewer_mode = "region"

    def __init__(self, app, mode, region, look, parent=None):
        super().__init__(app, tr("Ler ícones da tela") if mode == "icons" else tr("Ler barra da tela"), parent=parent)
        self.mode = mode
        self.look = normalize_look(look, mode)
        self.viewer = None
        self.crop = None
        r = normalize_region(region)
        b = self.body
        ttk.Label(b, justify="left", wraplength=560, text=(
            tr("Para contar ícones (ex.: corações de vida): marque a região com os ícones (Print em 3 s e arraste no "
               "print). Depois clique num ícone cheio na imagem abaixo para a cor cheia e num ícone vazio para a cor "
               "vazia. Vai para a variável como cheios/total, ex.: 2.75/4.") if mode == "icons" else
            tr("Para medir uma barra (ex.: vida): marque a região só com a barra, de ponta a ponta (Print em 3 s e "
               "arraste no print). Depois clique na parte cheia da barra na imagem abaixo. Vai para a variável em "
               "porcentagem, ex.: 70."))).grid(row=0, column=0, columnspan=2, sticky="w")
        rf = ttk.Frame(b)
        rf.grid(row=1, column=0, columnspan=2, sticky="w", pady=(10, 0))
        self.rv = {}
        for k, lbl, lo in (("x", "X:", -100000), ("y", "Y:", -100000), ("w", tr("Largura:"), 0), ("h", tr("Altura:"), 0)):
            ttk.Label(rf, text=lbl).pack(side="left", padx=(0 if k == "x" else 8, 2))
            self.rv[k] = tk.StringVar(value=str(r[k]))
            ttk.Spinbox(rf, textvariable=self.rv[k], from_=lo, to=100000, width=7, command=self._redraw).pack(side="left")
        bb = ttk.Frame(b)
        bb.grid(row=2, column=0, columnspan=2, sticky="w", pady=(8, 0))
        self.shot_btn = ttk.Button(bb, text=tr("Print em 3 s"), command=self._print_later)
        self.shot_btn.pack(side="left")
        self.test_btn = ttk.Button(bb, text=tr("Testar agora"), command=self._test)
        self.test_btn.pack(side="left", padx=6)
        self.cv = tk.Canvas(b, width=500, height=90, highlightthickness=1, highlightbackground=PAL["line"],
                            bg=PAL["panel"], cursor="crosshair")
        self.cv.grid(row=3, column=0, columnspan=2, sticky="w", pady=(10, 4))
        self.cv.bind("<Button-1>", self._pick)
        self.pick_var = tk.StringVar(value="full")
        pk = ttk.Frame(b)
        pk.grid(row=4, column=0, columnspan=2, sticky="w")
        if mode == "icons":
            ttk.Label(pk, text=tr("Clicar na imagem escolhe a:")).pack(side="left")
            ttk.Radiobutton(pk, text=tr("cor cheia"), variable=self.pick_var, value="full").pack(side="left", padx=6)
            ttk.Radiobutton(pk, text=tr("cor vazia"), variable=self.pick_var, value="empty").pack(side="left")
        else:
            ttk.Label(pk, text=tr("Clique na parte cheia da barra para escolher a cor cheia."),
                      foreground=PAL["muted"]).pack(side="left")
        cf = ttk.Frame(b)
        cf.grid(row=5, column=0, columnspan=2, sticky="w", pady=(8, 0))
        self.sw = {}
        self.col_text = {}
        for key, lbl in (("full", tr("Cor cheia:")),) + ((("empty", tr("Cor vazia:")),) if mode == "icons" else ()):
            ttk.Label(cf, text=lbl).pack(side="left", padx=(0 if key == "full" else 16, 4))
            self.sw[key] = tk.Label(cf, width=3, relief="solid", borderwidth=1)
            self.sw[key].pack(side="left")
            self.col_text[key] = tk.StringVar()
            ttk.Label(cf, textvariable=self.col_text[key], width=9).pack(side="left", padx=4)
        if mode == "icons":
            ttk.Button(cf, text=tr("Limpar"), command=lambda: self._set_color("empty", None)).pack(side="left")
        of = ttk.Frame(b)
        of.grid(row=6, column=0, columnspan=2, sticky="w", pady=(8, 0))
        ttk.Label(of, text=tr("Tolerância de cor:")).pack(side="left")
        self.tol_var = tk.StringVar(value=str(self.look["tol"]))
        ttk.Spinbox(of, textvariable=self.tol_var, from_=0, to=255, width=5, command=self._update).pack(side="left", padx=4)
        if mode == "icons":
            ttk.Label(of, text=tr("Frações:")).pack(side="left", padx=(16, 4))
            self.step_labels = {1.0: tr("só ícones inteiros"), 0.5: tr("meio ícone"), 0.25: tr("quarto de ícone")}
            self.step_var = tk.StringVar(value=self.step_labels[self.look["step"]])
            sc = ttk.Combobox(of, textvariable=self.step_var, state="readonly", width=16,
                              values=list(self.step_labels.values()))
            sc.pack(side="left")
            sc.bind("<<ComboboxSelected>>", lambda e: self._update())
        rf2 = ttk.Frame(b)
        rf2.grid(row=7, column=0, columnspan=2, sticky="w", pady=(8, 0))
        ttk.Button(rf2, text=tr("Calibrar com esta imagem"), command=self._calibrate).pack(side="left")
        self.ref_text = tk.StringVar()
        ttk.Label(rf2, textvariable=self.ref_text, foreground=PAL["muted"]).pack(side="left", padx=8)
        self.result = None
        self.res_text = tk.StringVar(value=tr("Tire um print ou clique em Testar agora para ver a região aqui."))
        self.res_lbl = tk.Label(b, textvariable=self.res_text, anchor="w", justify="left", padx=8, pady=4,
                                wraplength=560, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        self.res_lbl.grid(row=8, column=0, columnspan=2, sticky="we", pady=(10, 0))
        for key in self.sw:
            self._set_color(key, self.look.get(key), update=False)
        self._ref_label()
        self.add_buttons()

    # usados pelo ScreenshotViewer (modo região)
    def region_now(self):
        try:
            return normalize_region({k: v.get() for k, v in self.rv.items()})
        except ValueError:
            return None

    def set_region(self, r):
        for k in ("x", "y", "w", "h"):
            self.rv[k].set(str(r[k]))
        self._redraw()

    def _redraw(self):
        if self.viewer is not None and self.viewer.winfo_exists():
            self.viewer.draw_marks()
            r = self.region_now()
            v = self.viewer
            if r and r["w"] > 0 and r["h"] > 0:
                self.crop = crop_bgra(v.W, v.H, v.raw, r["x"] - v.vx, r["y"] - v.vy, r["w"], r["h"])
                self._render()

    def _test(self):
        if not need_ddocr(self.app, self, text=False):
            return
        r = self.region_now()
        if not r or r["w"] <= 0 or r["h"] <= 0:
            messagebox.showinfo(APP_NAME, tr("Escolha a região primeiro (Print em 3 s, ou digite X, Y, largura e altura)."),
                                parent=self)
            return
        def read(hidden):
            self.crop = grab_region(r)
            restore_app_windows(hidden, self)
            self._render()
        self._test_countdown(3, read)

    def _render(self):
        self.cv.delete("all")
        if not self.crop:
            return
        w, h, raw = self.crop
        self.photo, self.k = bgra_photo(self, w, h, raw, 500, 150)
        self.cv.configure(width=self.photo.width(), height=self.photo.height())
        self.cv.create_image(0, 0, anchor="nw", image=self.photo)
        self._update()

    def _set_color(self, key, col, update=True):
        self.look[key] = col
        self.sw[key].configure(bg=col or PAL["panel"])
        self.col_text[key].set(col or tr("nenhuma"))
        if update:
            self._update()

    def _pick(self, e):
        if not self.crop:
            return
        w, h, raw = self.crop
        x, y = int(e.x / self.k), int(e.y / self.k)
        if 0 <= x < w and 0 <= y < h:
            o = (y * w + x) * 4
            self._set_color(self.pick_var.get(), rgb_hex((raw[o + 2], raw[o + 1], raw[o])))
            if self.mode == "icons" and self.pick_var.get() == "full" and not self.look.get("empty"):
                self.pick_var.set("empty")

    def _current(self):
        look = dict(self.look)
        look["tol"] = _to_int(self.tol_var.get(), tr("Tolerância"), 0, 255)
        if self.mode == "icons":
            look["step"] = next((k for k, v in self.step_labels.items() if v == self.step_var.get()), 0.5)
        return normalize_look(look, self.mode)

    def _update(self):
        try:
            look = self._current()
        except ValueError:
            return
        if not self.crop:
            return
        if not look.get("full"):
            self.res_text.set(tr("Clique na imagem para escolher a cor cheia."))
            self.res_lbl.configure(bg=PAL["chip_bg"], fg=PAL["ink2"])
            return
        v = read_image_value(self.mode, *self.crop, look)
        self.res_text.set(tr("Resultado nesta imagem: {v}", v=v + ("%" if self.mode == "bar" else "")))
        self.res_lbl.configure(bg=PAL["info_bg"], fg=PAL["info_ink"])

    def _ref_label(self):
        n = self.look.get("ref", 0)
        if self.mode == "icons":
            self.ref_text.set(tr("Ícone cheio = {n} pixels", n=n) if n else
                              tr("Sem calibrar: o ícone mais cheio de cada leitura vale 1 (use uma imagem com um ícone cheio)"))
        else:
            self.ref_text.set(tr("Barra cheia = {n} colunas", n=n) if n else
                              tr("Sem calibrar: a barra cheia é a região inteira (use uma imagem com a barra cheia)"))

    def _calibrate(self):
        try:
            look = self._current()
        except ValueError as e:
            messagebox.showerror(APP_NAME, str(e), parent=self)
            return
        if not self.crop or not look.get("full"):
            messagebox.showinfo(APP_NAME, tr("Tire um print (ou Testar agora) e escolha a cor cheia antes."), parent=self)
            return
        w, h, raw = self.crop
        m = color_mask(rgb_array(w, h, raw), look["full"], look["tol"])
        if self.mode == "icons":
            look0 = dict(look, ref=0)
            got, total = count_icons(w, h, raw, look0)
            if not total:
                messagebox.showinfo(APP_NAME, tr("Não achei ícones com essa cor na imagem."), parent=self)
                return
            fills = []
            for y0, y1 in _runs(m.any(axis=1), gap=3):
                for x0, x1 in _runs(m[y0:y1].any(axis=0), gap=2):
                    fills.append(int(m[y0:y1, x0:x1].sum()))
            self.look["ref"] = max(fills) if fills else 0
        else:
            prof = m.mean(axis=0) if w >= h else m.mean(axis=1)
            self.look["ref"] = int((prof >= 0.3).sum())
        self._ref_label()
        self._update()

    def apply(self):
        r = normalize_region({k: v.get() for k, v in self.rv.items()})
        if r["w"] <= 0 or r["h"] <= 0:
            raise ValueError(tr("Escolha a região (largura e altura maiores que 0)."))
        look = self._current()
        if not look.get("full"):
            raise ValueError(tr("Clique na imagem para escolher a cor cheia."))
        return {"region": r, "look": look}


def fmt_timer(sec):
    """12.345 -> "00:12.34"; com 1 hora ou mais: "1:02:03.45"."""
    cs = int(max(0.0, sec) * 100 + 1e-6)
    h, rem = divmod(cs, 360000)
    m, rem = divmod(rem, 6000)
    sec_, c = divmod(rem, 100)
    return f"{h}:{m:02d}:{sec_:02d}.{c:02d}" if h else f"{m:02d}:{sec_:02d}.{c:02d}"


def cond_ready(cond):
    """A condição tem o que checar? (sem pixels, sem texto/região ou sem nome de variável: não)."""
    kind = cond_kind(cond)
    if kind == "text":
        r = cond.get("region") or {}
        return bool(cond.get("text")) and r.get("w", 0) > 0 and r.get("h", 0) > 0
    if kind == "var":
        return bool(cond.get("name"))
    return bool(cond.get("pixels"))


_u32 = ctypes.WinDLL("user32")          # cópia própria: os restype daqui não mexem no user32 do resto do app
_u32.GetAncestor.restype = wintypes.HWND
_u32.GetAncestor.argtypes = [wintypes.HWND, ctypes.c_uint]
WS_EX_NOACTIVATE = 0x08000000


class TimerWindow(tk.Toplevel):
    """Cronômetro simples (atalho "timer", Ctrl+Alt+T) e programado (atalho "timer_prog", Ctrl+Alt+Y): janela sem
    a barra do Windows, com a faixa azul (arrasta por ela; o ✕ fecha). Fica por cima do jogo sem roubar o foco,
    ou some enquanto conta ("Mostrar por cima do jogo" desmarcado) e volta com o resultado."""

    def __init__(self, app, kind):
        super().__init__(app.root)
        self.app, self.kind = app, kind
        self.prog = kind == "timer_prog"
        self.withdraw()
        self.overrideredirect(True)
        self.configure(bg=PAL["line"])
        self.state_ = "idle"            # idle, config, running, stopped (simples), done, limit, cancel
        self.t0 = 0.0
        self.stop_ev = None
        self.outcome = None             # resultado do programado vindo da thread: ("done"|"limit", segundos)
        self._noact = None
        self._drag_xy = None
        st = self.settings()
        outer = tk.Frame(self, bg=PAL["bg"])
        outer.pack(fill="both", expand=True, padx=1, pady=1)
        band = tk.Frame(outer, bg=PAL["primary"])
        band.pack(fill="x")
        title = tr("Cronômetro programado") if self.prog else tr("Cronômetro")
        tl = tk.Label(band, text=title.upper(), bg=PAL["primary"], fg=PAL["on_primary"], anchor="w", padx=12, pady=5,
                      font=BAND_FONT or ("Segoe UI Semibold", 11))
        tl.pack(side="left", fill="x", expand=True)
        x = tk.Label(band, text="✕", bg=PAL["primary"], fg=PAL["on_primary"], font=("Segoe UI", 11), padx=10,
                     cursor="hand2")
        x.pack(side="right", fill="y")
        x.bind("<Button-1>", lambda e: self.close())
        x.bind("<Enter>", lambda e: x.configure(bg=PAL["rec"]))
        x.bind("<Leave>", lambda e: x.configure(bg=PAL["primary"]))
        for w in (band, tl):
            w.bind("<ButtonPress-1>", self._drag_start)
            w.bind("<B1-Motion>", self._drag)
            w.bind("<ButtonRelease-1>", lambda e: self._save_pos())
        body = tk.Frame(outer, bg=PAL["bg"], padx=14, pady=12)
        body.pack(fill="both", expand=True)
        big = ("Consolas", 30, "bold")
        self.time_var = tk.StringVar(value=fmt_timer(0))
        self.time_lbl = tk.Label(body, textvariable=self.time_var, font=big, bg=PAL["bg"], fg=PAL["ink"])
        self.result_lbl = tk.Label(body, textvariable=self.time_var, font=big, padx=18, pady=4)
        self.status_var = tk.StringVar()
        self.status_lbl = tk.Label(body, textvariable=self.status_var, bg=PAL["bg"], fg=PAL["muted"],
                                   font=("Segoe UI", 9), wraplength=280, justify="center")
        self.cfg_frame = tk.Frame(body, bg=PAL["bg"])
        if self.prog:
            self._build_prog(self.cfg_frame, st)
        self.on_top = tk.BooleanVar(value=st.get("on_top", True) is not False)
        self.sound = tk.BooleanVar(value=st.get("sound", True) is not False)
        self.opts = tk.Frame(body, bg=PAL["primary"], padx=10, pady=4)
        boxes = ([(tr("Som ao terminar"), self.sound)] if self.prog else []) + [(tr("Mostrar por cima do jogo"), self.on_top)]
        for text, var in boxes:
            tk.Checkbutton(self.opts, text=text, variable=var, command=self._save_settings, anchor="w",
                           bg=PAL["primary"], fg=PAL["on_primary"], activebackground=PAL["primary"],
                           activeforeground=PAL["on_primary"], selectcolor=PAL["primary_lo"], highlightthickness=0,
                           bd=0, font=("Segoe UI", 9), cursor="hand2").pack(anchor="w", fill="x", pady=1)
        self.hint_var = tk.StringVar()
        self.hint_lbl = tk.Label(body, textvariable=self.hint_var, bg=PAL["chip_bg"], fg=PAL["ink2"],
                                 font=("Segoe UI", 9), wraplength=260, justify="center", padx=8, pady=5)
        self.again_btn = ttk.Button(body, text=tr("Medir de novo"), command=self.start)
        self._layout()
        self._place()
        self._tick()

    # ------------------------------------------------------------ configuração guardada
    def settings(self):
        t = self.app.cfg.setdefault("timer", {})
        return t.setdefault("prog" if self.prog else "simple", {})

    @staticmethod
    def _num(var, default, lo, hi):
        try:
            v = float(str(var.get()).replace(",", ".").strip())
        except ValueError:
            return default
        v = min(max(v, lo), hi)
        return int(v) if v.is_integer() else v

    def _save_settings(self):
        st = self.settings()
        st["on_top"] = self.on_top.get()
        if self.prog:
            st["sound"] = self.sound.get()
            st["cond"] = self.cond
            st["every"] = self._num(self.every_var, 50, 10, 60000)
            st["limit"] = self._num(self.limit_var, 20, 0, 86400)
        save_config(self.app.cfg)
        if self.state_ == "running":           # mudou a caixa enquanto conta: mostra ou esconde já
            if self.on_top.get():
                self._show()
            else:
                self.withdraw()

    def _build_prog(self, f, st):
        try:
            cond = normalize_cond(st.get("cond") or {})
        except ValueError:
            cond = normalize_cond({})
        self.cond = cond
        self.conds = {cond_kind(cond): cond}
        r1 = tk.Frame(f, bg=PAL["bg"])
        r1.pack(anchor="w")
        ttk.Label(r1, text=tr("Terminar quando:")).pack(side="left")
        self.kind_var = tk.StringVar(value=tr(COND_KIND_LABELS[cond_kind(cond)]))
        kc = ttk.Combobox(r1, textvariable=self.kind_var, state="readonly", width=22,
                          values=[tr(COND_KIND_LABELS[k]) for k in COND_KINDS])
        kc.pack(side="left", padx=(6, 0))
        kc.bind("<<ComboboxSelected>>", lambda e: self._kind_changed())
        ttk.Button(f, text=tr("Editar condição"), command=self._edit_cond).pack(anchor="w", pady=(6, 0))
        self.cond_text = tk.StringVar(value=cond_summary(cond))
        tk.Label(f, textvariable=self.cond_text, bg=PAL["bg"], fg=PAL["ink2"], font=("Segoe UI", 9), wraplength=300,
                 justify="left").pack(anchor="w", pady=(4, 0))
        self.every_var = tk.StringVar(value=str(st.get("every", 50)))
        self.limit_var = tk.StringVar(value=str(st.get("limit", 20)))
        for label, var, unit, lo, hi, inc in ((tr("Checar a cada"), self.every_var, tr("ms"), 10, 60000, 10),
                                              (tr("Tempo máximo"), self.limit_var, tr("s (0 = sem limite)"), 0, 86400, 5)):
            r = tk.Frame(f, bg=PAL["bg"])
            r.pack(anchor="w", pady=(6, 0))
            ttk.Label(r, text=label).pack(side="left")
            sp = ttk.Spinbox(r, textvariable=var, from_=lo, to=hi, increment=inc, width=7, command=self._save_settings)
            sp.pack(side="left", padx=6)
            sp.bind("<FocusOut>", lambda e: self._save_settings())
            sp.bind("<Return>", lambda e: self._save_settings())
            ttk.Label(r, text=unit, foreground=PAL["muted"]).pack(side="left")

    def _kind_changed(self):
        kind = next((k for k in COND_KINDS if tr(COND_KIND_LABELS[k]) == self.kind_var.get()), "image")
        if kind not in self.conds:
            self.conds[kind] = normalize_cond({"kind": kind})
        self.cond = self.conds[kind]
        self.cond_text.set(cond_summary(self.cond))
        self._save_settings()
        self._edit_cond()

    def _edit_cond(self):
        if self.state_ == "running":
            return
        names = sorted({n for m in self.app.lib.macros.values() for n in macro_var_names(m["steps"])}, key=str.lower)
        self.attributes("-topmost", False)          # a janela da condição tem que ficar na frente desta
        try:
            res = open_cond_dialog(self.app, self.cond, var_names=names)
        finally:
            if self.winfo_exists():
                self.attributes("-topmost", True)
        if res is not None and self.winfo_exists():
            self.cond = self.conds[cond_kind(res)] = res
            self.kind_var.set(tr(COND_KIND_LABELS[cond_kind(res)]))
            self.cond_text.set(cond_summary(res))
            self.status_var.set("")
            self._save_settings()
            self._layout()

    # ------------------------------------------------------------ janela
    def _set_noactivate(self, on):
        """Com WS_EX_NOACTIVATE a janela aparece e recebe cliques sem tirar o foco do jogo."""
        if self._noact == on:
            return
        try:
            self.update_idletasks()
            hwnd = _u32.GetAncestor(wintypes.HWND(self.winfo_id()), 2)
            ex = _u32.GetWindowLongW(hwnd, -20)
            _u32.SetWindowLongW(hwnd, -20, (ex | WS_EX_NOACTIVATE) if on else (ex & ~WS_EX_NOACTIVATE))
            self._noact = on
        except Exception:
            log_exception("cronômetro: janela sem foco")

    def _show(self, activate=False):
        self._set_noactivate(not activate)
        self.attributes("-topmost", True)
        self.deiconify()
        self.lift()

    def _place(self):
        self.update_idletasks()
        pos = self.settings().get("pos")
        w, h = max(self.winfo_reqwidth(), 200), max(self.winfo_reqheight(), 100)
        if (isinstance(pos, list) and len(pos) == 2 and all(isinstance(v, int) for v in pos)
                and geometry_on_screen(f"{w}x{h}+{pos[0]}+{pos[1]}")):
            x, y = pos
        else:
            x, y = self.winfo_screenwidth() - w - 40, 80
        self.geometry(f"+{x}+{y}")

    def _drag_start(self, e):
        self._drag_xy = (e.x_root - self.winfo_x(), e.y_root - self.winfo_y())

    def _drag(self, e):
        if self._drag_xy:
            self.geometry(f"+{e.x_root - self._drag_xy[0]}+{e.y_root - self._drag_xy[1]}")

    def _save_pos(self):
        self._drag_xy = None
        try:
            self.settings()["pos"] = [self.winfo_x(), self.winfo_y()]
            save_config(self.app.cfg)
        except tk.TclError:
            pass

    def _layout(self):
        for w in (self.time_lbl, self.result_lbl, self.status_lbl, self.cfg_frame, self.opts, self.hint_lbl,
                  self.again_btn):
            w.pack_forget()
        st = self.state_
        if self.prog:
            self.hint_var.set(tr("{hk} inicia · de novo cancela", hk=self.app.hk_name("timer_prog")))
            if st == "running":
                self.time_lbl.pack(fill="x")
                self.status_var.set(tr("Esperando: {c}", c=cond_summary(self.cond)))
                self.status_lbl.configure(bg=PAL["bg"], fg=PAL["muted"])
                self.status_lbl.pack(fill="x")
                self.hint_lbl.pack(fill="x", pady=(10, 0))
            elif st in ("done", "limit", "cancel"):
                self.result_lbl.pack(fill="x")
                if st == "cancel":
                    self.status_var.set(tr("Cancelado"))
                    self.status_lbl.configure(bg=PAL["bg"], fg=PAL["muted"])
                    self.status_lbl.pack(fill="x", pady=(4, 0))
                self.again_btn.pack(pady=(10, 0))
            else:
                self.cfg_frame.pack(fill="x")
                self.opts.pack(fill="x", pady=(10, 0))
                if self.status_var.get():
                    self.status_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
                    self.status_lbl.pack(fill="x", pady=(10, 0))
                self.hint_lbl.pack(fill="x", pady=(10, 0))
        else:
            self.hint_var.set(tr("{hk} inicia. Aperte de novo para encerrar e mais uma vez para medir de novo.",
                                 hk=self.app.hk_name("timer")))
            (self.result_lbl if st == "stopped" else self.time_lbl).pack(fill="x")
            self.opts.pack(fill="x", pady=(10, 0))
            self.hint_lbl.pack(fill="x", pady=(10, 0))

    # ------------------------------------------------------------ cronômetro
    def open_config(self):
        """Programado, 1º atalho: mostra a configuração (dá para digitar, então esta janela pode pegar o foco)."""
        self.state_ = "config"
        self._layout()
        self._show(activate=True)

    def hotkey(self):
        if self.state_ == "running":
            if self.prog:
                self.finish("cancel", time.perf_counter() - self.t0)
            else:
                self.stop()
        else:
            self.start()

    def start(self):
        if self.prog:
            self._save_settings()
            if not cond_ready(self.cond):
                self.status_var.set(tr("Escolha a condição primeiro (Editar condição)."))
                self.state_ = "config"
                self._layout()
                self._show(activate=True)
                return
            self.status_var.set("")
        self.outcome = None
        self.t0 = time.perf_counter()
        self.state_ = "running"
        self.time_var.set(fmt_timer(0))
        self._layout()
        if self.prog:
            self.stop_ev = threading.Event()
            every = self._num(self.every_var, 50, 10, 60000) / 1000.0
            limit = float(self._num(self.limit_var, 20, 0, 86400))
            threading.Thread(target=self._watch, args=(self.stop_ev, dict(self.cond), every, limit, self.t0),
                             name="cronometro", daemon=True).start()
        if self.on_top.get():
            self._show()
        else:
            self.withdraw()

    def _watch(self, ev, cond, every, limit, t0):
        """Thread do programado: checa a condição a cada "every" s até dar verdadeiro ou passar o limite."""
        nxt = t0
        while not ev.is_set():
            t = time.perf_counter()
            try:
                ok = eval_cond(cond, screen_colors, getattr(self.app, "live_vars", None) or {}, OCR.read_region)[0]
            except Exception:
                log_exception("cronômetro programado")
                ok = False
            if ev.is_set():
                return
            if ok:
                self.outcome = ("done", t - t0)
                return
            now = time.perf_counter()
            if limit and now - t0 >= limit:
                self.outcome = ("limit", limit)
                return
            nxt = max(nxt + every, now)
            wait = nxt - now
            if limit:
                wait = min(wait, max(0.0, t0 + limit - now))
            ev.wait(wait)

    def stop(self):
        """Simples: encerra e mostra o tempo no bloco verde."""
        self.state_ = "stopped"
        self.time_var.set(fmt_timer(time.perf_counter() - self.t0))
        self.result_lbl.configure(bg=PAL["ok_bg"], fg=PAL["ok_ink"])
        self._layout()
        self._show()

    def finish(self, how, secs):
        """Programado: done = a condição aconteceu (verde), limit = tempo máximo (vermelho), cancel (cinza)."""
        if self.stop_ev is not None:
            self.stop_ev.set()
        self.state_ = how
        self.time_var.set(fmt_timer(secs))
        bg, fg = {"done": (PAL["ok_bg"], PAL["ok_ink"]), "limit": (PAL["bad_bg"], PAL["bad_ink"])}.get(
            how, (PAL["chip_bg"], PAL["ink2"]))
        self.result_lbl.configure(bg=bg, fg=fg)
        self._layout()
        self._show()
        if how != "cancel" and self.sound.get():
            beep("done", True)

    def _tick(self):
        if not self.winfo_exists():
            return
        if self.state_ == "running":
            if self.prog and self.outcome:
                self.finish(*self.outcome)
            else:
                self.time_var.set(fmt_timer(time.perf_counter() - self.t0))
        self.after(31, self._tick)

    def close(self):
        if self.stop_ev is not None:
            self.stop_ev.set()
        self._save_pos()
        self.app.timers.pop(self.kind, None)
        self.destroy()


class VarsWindow(tk.Toplevel):
    """Variáveis da macro selecionada (ou da que está tocando) com o valor atual. Fica por cima das outras
    janelas e atualiza ao vivo; depois da reprodução, mostra os valores do fim."""

    def __init__(self, app):
        super().__init__(app.root)
        self.app = app
        self.title(tr("Variáveis — {app}", app=APP_NAME))
        self.configure(bg=PAL["bg"])
        self.attributes("-topmost", True)
        self.minsize(320, 220)
        outer, body = band_panel(self, tr("Variáveis"))
        outer.pack(fill="both", expand=True, padx=8, pady=8)
        ttk.Label(body, text=tr("Valor de cada variável durante a reprodução (fica o da última vez)."),
                  foreground=PAL["muted"], wraplength=360, justify="left").pack(anchor="w")
        self.tree = ttk.Treeview(body, columns=("n", "v"), show="headings", height=9, selectmode="browse")
        self.tree.heading("n", text=tr("Variável"), anchor="w")
        self.tree.heading("v", text=tr("Valor"), anchor="w")
        self.tree.column("n", width=140)
        self.tree.column("v", width=220)
        self.tree.pack(fill="both", expand=True, pady=(8, 0))
        self.tree.tag_configure("empty", foreground=PAL["muted"])
        self.macro_text = tk.StringVar()
        ttk.Label(body, textvariable=self.macro_text, foreground=PAL["ink2"]).pack(anchor="w", pady=(6, 0))
        self.bind("<Escape>", lambda e: self.destroy())
        r = app.root
        self.geometry(f"+{r.winfo_rootx() + max(0, r.winfo_width() - 420)}+{r.winfo_rooty() + 120}")
        self.refresh()
        self._tick()

    def _macro(self):
        app = self.app
        m = app.lib.macros.get(getattr(app, "playing_id", None))
        if m is None:
            try:
                m = app._cur()
            except Exception:
                m = None
        return m

    def refresh(self):
        if not self.winfo_exists():
            return
        m = self._macro()
        vals = getattr(self.app, "live_vars", {}) or {}
        names = macro_var_names(m["steps"]) if m else []
        keys = {var_key(n) for n in names}
        rows = [(n, vals.get(var_key(n))) for n in names] + [(k, v) for k, v in vals.items() if k not in keys]
        sel = self.tree.selection()
        self.tree.delete(*self.tree.get_children())
        for i, (n, v) in enumerate(rows):
            self.tree.insert("", "end", iid=str(i), values=(n, tr("(sem valor)") if v is None else (v if v != "" else '""')),
                             tags=("empty",) if v is None else ())
        if sel and self.tree.exists(sel[0]):
            self.tree.selection_set(sel)
        self.macro_text.set(tr("Macro: {m}", m=m["name"]) if m else tr("Nenhuma macro selecionada."))
        if not rows:
            self.macro_text.set(self.macro_text.get() + "  " + tr("(esta macro não usa variáveis)"))

    def _tick(self):
        if self.winfo_exists():
            self.refresh()
            self.after(700, self._tick)


class VarCondDialog(Modal):
    """Condição de variável: nome, comparação e valor."""

    def __init__(self, app, cond, var_names=(), parent=None):
        super().__init__(app, tr("Condição de variável"), parent=parent)
        c = normalize_cond(dict(cond, kind="var"))
        b = self.body
        ttk.Label(b, text=tr("Variável:")).grid(row=0, column=0, sticky="w", pady=3)
        self.name_var = tk.StringVar(value=c["name"] or (var_names[0] if var_names else ""))
        ttk.Combobox(b, textvariable=self.name_var, width=22, values=list(var_names)).grid(row=0, column=1, sticky="w")
        ttk.Label(b, text=tr("Comparação:")).grid(row=1, column=0, sticky="w", pady=3)
        self.op_var = tk.StringVar(value=tr(VAR_OP_LABELS[c["op"]]))
        ttk.Combobox(b, textvariable=self.op_var, state="readonly", width=10,
                     values=[tr(VAR_OP_LABELS[o]) for o in VAR_OPS]).grid(row=1, column=1, sticky="w")
        ttk.Label(b, text=tr("Valor:")).grid(row=2, column=0, sticky="w", pady=3)
        self.value_var = tk.StringVar(value=c["value"])
        ttk.Entry(b, textvariable=self.value_var, width=24).grid(row=2, column=1, sticky="w")
        ttk.Label(b, foreground=PAL["muted"], justify="left", wraplength=420, text=tr(
            "Valor numérico: compara como número (de um texto lido da tela, usa o primeiro número). "
            "Texto: = e ≠ não diferenciam maiúsculas nem acentos; \"contém\" procura o valor dentro da variável. "
            "Variável que ainda não recebeu valor vale \"\" (vazio).")).grid(row=3, column=0, columnspan=2,
                                                                         sticky="w", pady=(10, 0))
        self.add_buttons()

    def apply(self):
        op = next((o for o in VAR_OPS if tr(VAR_OP_LABELS[o]) == self.op_var.get()), "==")
        return normalize_cond({"kind": "var", "name": normalize_var_name(self.name_var.get()), "op": op,
                               "value": self.value_var.get().strip()})


def make_flag(master, code, w=24, h=16):
    """Bandeirinha retangular, desenhada pixel a pixel (o Tk não mostra emoji de bandeira), com contorno fino."""
    img = tk.PhotoImage(master=master, width=w, height=h)
    cx, cy = (w - 1) / 2, (h - 1) / 2
    for y in range(h):
        for x in range(w):
            if x in (0, w - 1) or y in (0, h - 1):
                col = "#7a7a7a"                                  # contorno
            elif code == "pt":                                   # Brasil
                col = "#009c3b"
                if abs(x - cx) / (w * 0.40) + abs(y - cy) / (h * 0.36) <= 1:
                    col = "#ffdf00"
                if math.hypot(x - cx, y - cy) <= h * 0.21:
                    col = "#002776"
            else:                                                # EUA
                col = "#b22234" if int((y - 1) / ((h - 2) / 7)) % 2 == 0 else "#ffffff"
                if x < w * 0.45 and y < h * 0.55:
                    col = "#3c3b6e"
                    if (x + y) % 3 == 0 and 2 <= x and 2 <= y:
                        col = "#ffffff"
            img.put(col, (x, y))
    return img


class FolderDeleteDialog(Modal):
    """Excluir pasta: Sim = só a pasta (macros ficam); "Apagar macros dentro da pasta" = pasta e macros
    (vão para macros\\trash); Não = nada. show() devolve "keep", "all" ou None."""

    def __init__(self, app, question, n_inside):
        super().__init__(app, APP_NAME, band=False)      # pergunta curta: sem faixa
        b = self.body
        ttk.Label(b, image="::tk::icons::question").grid(row=0, column=0, sticky="n", padx=(0, 12))
        ttk.Label(b, justify="left", text=question + tr("\n\nAs macros de dentro NÃO são apagadas: ficam na "
                  "biblioteca, fora de pasta.")).grid(row=0, column=1, sticky="w")
        bf = ttk.Frame(self, padding=(14, 0, 14, 14))
        bf.pack(fill="x")
        danger = ttk.Button(bf, command=self._all,
                            text=tr("Apagar macros dentro da pasta ({n_inside})", n_inside=n_inside))
        danger.pack(side="left")
        if not n_inside:
            danger.state(["disabled"])
        ttk.Button(bf, text=tr("Não"), command=self.cancel).pack(side="right")
        yes = ttk.Button(bf, text=tr("Sim"), command=self.ok)
        yes.pack(side="right", padx=(0, 8))
        self.bind("<Return>", lambda e: self.ok())
        yes.focus_set()

    def apply(self):
        return "keep"

    def _all(self):
        self.result = "all"
        self.destroy()


class AdjustDialog(Modal):
    def __init__(self, app, n_selected):
        super().__init__(app, tr("Ajustar esperas"))
        b = self.body
        self.op = tk.StringVar(value="pct")
        self.value = tk.StringVar(value="50")
        self.scope = tk.StringVar(value="sel" if n_selected else "all")
        self.moves = tk.BooleanVar(value=True)
        ttk.Label(b, text=tr("O que fazer com a espera (ms) dos passos:")).grid(row=0, column=0, columnspan=2, sticky="w")
        ttk.Radiobutton(b, text=tr("Mudar para uma % do valor atual (50 = metade do tempo, 200 = o dobro)"),
                        variable=self.op, value="pct").grid(row=1, column=0, columnspan=2, sticky="w", pady=2)
        ttk.Radiobutton(b, text=tr("Definir todas para o mesmo valor (ms)"),
                        variable=self.op, value="set").grid(row=2, column=0, columnspan=2, sticky="w", pady=2)
        ttk.Radiobutton(b, text=tr("Somar ms (use número negativo para diminuir)"),
                        variable=self.op, value="add").grid(row=3, column=0, columnspan=2, sticky="w", pady=2)
        ttk.Label(b, text=tr("Valor:")).grid(row=4, column=0, sticky="w", pady=(8, 2))
        e = ttk.Entry(b, textvariable=self.value, width=12)
        e.grid(row=4, column=1, sticky="w", pady=(8, 2))
        e.focus_set()
        ttk.Separator(b).grid(row=5, column=0, columnspan=2, sticky="we", pady=8)
        rs = ttk.Radiobutton(b, text=tr("Só nos passos selecionados ({n_selected})", n_selected=n_selected), variable=self.scope, value="sel")
        rs.grid(row=6, column=0, columnspan=2, sticky="w")
        if not n_selected:
            rs.state(["disabled"])
        ttk.Radiobutton(b, text=tr("Em todos os passos"), variable=self.scope,
                        value="all").grid(row=7, column=0, columnspan=2, sticky="w")
        ttk.Checkbutton(b, text=tr("Incluir os movimentos do mouse"),
                        variable=self.moves).grid(row=8, column=0, columnspan=2, sticky="w", pady=(6, 0))
        self.add_buttons(tr("Aplicar"))

    def apply(self):
        op = self.op.get()
        v = _to_int(self.value.get(), tr("Valor"), 0 if op != "add" else None)
        return op, v, self.scope.get(), self.moves.get()


class TrashDialog(Modal):
    """Lembrete: a pasta macros\\trash tem muitas macros excluídas (ou velhas). Esvaziar manda para a
    Lixeira do Windows (dá para restaurar de lá)."""

    def __init__(self, app, count, days):
        super().__init__(app, tr("Macros excluídas"))
        b = self.body
        ttk.Label(b, wraplength=460, justify="left", text=tr(
            "A pasta macros\\trash tem {n} macro(s) excluída(s); a mais antiga foi excluída há {d} dia(s). Elas "
            "só servem para recuperar uma macro apagada por engano.", n=count, d=days)).pack(anchor="w")
        ttk.Label(b, wraplength=460, justify="left", foreground=PAL["muted"], text=tr(
            "Esvaziar manda os arquivos para a Lixeira do Windows: dá para restaurar de lá, até você esvaziar a "
            "Lixeira.")).pack(anchor="w", pady=(8, 0))
        self.never = tk.BooleanVar(value=False)
        ttk.Checkbutton(b, text=tr("Não lembrar mais (dá para ligar de novo em Opções > Geral)"),
                        variable=self.never).pack(anchor="w", pady=(10, 0))
        self.status = tk.StringVar()
        self.status_lbl = tk.Label(b, textvariable=self.status, anchor="w", justify="left", wraplength=460, padx=8,
                                   pady=4, bg=PAL["chip_bg"], fg=PAL["ink2"], font=("Segoe UI", 9))
        bf = ttk.Frame(self, padding=(14, 0, 14, 14))
        bf.pack(fill="x")
        ttk.Button(bf, text=tr("Agora não"), command=self.cancel).pack(side="right")
        ttk.Button(bf, text=tr("Abrir a pasta"), command=self._open).pack(side="right", padx=(0, 8))
        self.empty_btn = ttk.Button(bf, text=tr("Esvaziar"), command=self._empty)
        self.empty_btn.pack(side="right", padx=(0, 8))
        self.bind("<Return>", lambda e: self._empty())

    def _remember(self):
        if self.never.get():
            self.app.cfg["trash_remind"] = False
            save_config(self.app.cfg)

    def _open(self):
        try:
            os.makedirs(TRASH_DIR, exist_ok=True)
            os.startfile(TRASH_DIR)
        except OSError as e:
            messagebox.showerror(APP_NAME, str(e), parent=self)

    def _empty(self):
        files = [p for p, _ in trash_items()]
        if to_recycle_bin(files):
            self._remember()
            self.result = len(files)
            self.app._set_idle_status(tr("{n} macro(s) excluída(s) foram para a Lixeira do Windows.", n=len(files)))
            self.destroy()
        else:
            self.status.set(tr("Não consegui mandar tudo para a Lixeira do Windows. Abra a pasta e veja."))
            self.status_lbl.configure(bg=PAL["bad_bg"], fg=PAL["bad_ink"])
            self.status_lbl.pack(fill="x", pady=(10, 0))

    def cancel(self):
        self._remember()
        super().cancel()


class OptionsDialog(Modal):
    """Opções com barra lateral (Geral, Gravação, Aparência, Atalhos) e a faixa azul do cartão em cada seção."""
    SECTIONS = ("general", "recording", "appearance", "hotkeys")

    def __init__(self, app):
        super().__init__(app, tr("Opções"), band=False)   # a faixa fica no painel da seção
        cfg = app.cfg
        names = {"general": tr("  Geral  ").strip(), "recording": tr("Gravação"), "appearance": tr("Aparência"),
                 "hotkeys": tr("  Atalhos  ").strip()}
        self.names = names
        # barra lateral: a seção escolhida fica num bloco azul (como as teclas do cartão)
        nav = tk.Frame(self.body, bg=PAL["panel"], highlightthickness=1, highlightbackground=PAL["line"])
        nav.pack(side="left", fill="y")
        self.nav_items = {}
        for key in self.SECTIONS:
            lb = tk.Label(nav, text=names[key], anchor="w", padx=16, pady=8, width=14, bg=PAL["panel"], fg=PAL["ink"],
                          cursor="hand2", takefocus=1)
            lb.pack(fill="x")
            lb.bind("<Button-1>", lambda e, k=key: self.select_section(k))
            lb.bind("<Enter>", lambda e, k=key: self._nav_hover(k, True))
            lb.bind("<Leave>", lambda e, k=key: self._nav_hover(k, False))
            self.nav_items[key] = lb
        right_outer, right = band_panel(self.body, names["general"])
        right_outer.pack(side="left", fill="both", expand=True, padx=(12, 0))
        self.band = right_outer.band_label
        stack = ttk.Frame(right)
        stack.pack(fill="both", expand=True)
        self.pages = {k: ttk.Frame(stack, padding=(4, 2)) for k in self.SECTIONS}
        for f in self.pages.values():
            f.grid(row=0, column=0, sticky="nsew")      # todas no mesmo lugar: a janela não muda de tamanho
        stack.columnconfigure(0, weight=1)
        stack.rowconfigure(0, weight=1)
        self.notebook = self                               # compatível com quem chamava notebook.select(i)
        self.current = None

        # --- Geral: idioma, minimizar, som
        g = self.pages["general"]
        self.minimize = tk.BooleanVar(value=cfg["minimize_on_button"])
        self.beep = tk.BooleanVar(value=cfg["beep"])
        lf = ttk.Frame(g)
        lf.grid(row=0, column=0, sticky="w", pady=(0, 12))
        ttk.Label(lf, text="Idioma / Language:").pack(side="left")
        self.lang = tk.StringVar(value=cfg.get("lang", "en"))
        self.flags = {code: make_flag(self, code) for code in LANGS}
        self.lang_btn = ttk.Menubutton(lf, compound="left", width=20)
        menu = tk.Menu(self.lang_btn, tearoff=False)
        for code in LANGS:
            menu.add_radiobutton(label="  " + LANG_NAMES[code], image=self.flags[code], compound="left",
                                 variable=self.lang, value=code, command=self._show_lang)
        self.lang_btn["menu"] = menu
        self.lang_btn.pack(side="left", padx=8)
        self._show_lang()
        ttk.Checkbutton(g, text=tr("Minimizar o app ao gravar/reproduzir pelos botões"),
                        variable=self.minimize).grid(row=1, column=0, sticky="w", pady=2)
        ttk.Checkbutton(g, text=tr("Som ao começar, salvar e descartar gravação e ao interromper a reprodução"),
                        variable=self.beep).grid(row=2, column=0, sticky="w", pady=2)
        self.trash_remind = tk.BooleanVar(value=cfg.get("trash_remind", True))
        ttk.Checkbutton(g, text=tr("Lembrar de esvaziar a pasta macros\\trash (com {n} macros ou depois de {d} dias)",
                                   n=TRASH_REMIND_COUNT, d=TRASH_REMIND_DAYS),
                        variable=self.trash_remind).grid(row=3, column=0, sticky="w", pady=(10, 2))
        trow = ttk.Frame(g)
        trow.grid(row=4, column=0, sticky="w", padx=(22, 0))
        self.trash_text = tk.StringVar()
        ttk.Label(trow, textvariable=self.trash_text, foreground=PAL["muted"]).pack(side="left")
        ttk.Button(trow, text=tr("Esvaziar agora"), command=self._trash_now).pack(side="left", padx=(10, 0))
        self._trash_refresh()

        # --- Gravação: mouse e intervalo
        r = self.pages["recording"]
        self.mode = tk.StringVar(value="clicks" if cfg["clicks_only"] else "full")
        self.min_move = tk.StringVar(value=str(cfg["min_move_ms"]))
        ttk.Label(r, text=tr("Gravação do mouse:")).grid(row=0, column=0, columnspan=2, sticky="w")
        ttk.Radiobutton(r, text=tr("Trajeto completo do mouse (padrão)"), variable=self.mode,
                        value="full").grid(row=1, column=0, columnspan=2, sticky="w", padx=12, pady=(4, 0))
        ttk.Radiobutton(r, text=tr("Só as posições dos cliques e da rolagem"), variable=self.mode,
                        value="clicks").grid(row=2, column=0, columnspan=2, sticky="w", padx=12, pady=(2, 0))
        ttk.Label(r, text=tr("Intervalo mínimo entre movimentos gravados (ms):")).grid(row=3, column=0, sticky="w",
                                                                                     pady=(14, 2))
        ttk.Spinbox(r, textvariable=self.min_move, from_=0, to=1000, width=6).grid(row=3, column=1, sticky="w",
                                                                                  padx=8, pady=(14, 2))
        ttk.Label(r, text=tr("(10 = até 100 movimentos por segundo; maior = arquivo menor, trajeto menos fiel)"),
                  foreground=PAL["muted"]).grid(row=4, column=0, columnspan=2, sticky="w")
        ttk.Label(r, text=tr("Leitura de texto na tela (OCR):")).grid(row=5, column=0, columnspan=2, sticky="w",
                                                                    pady=(16, 0))
        base, langs = ddocr_status()
        ok = base and OCR.language in langs
        self.ddocr_text = tk.StringVar()
        self.ddocr_lbl = ttk.Label(r, textvariable=self.ddocr_text)
        self.ddocr_lbl.grid(row=6, column=0, columnspan=2, sticky="w", padx=12, pady=(4, 0))
        ttk.Button(r, text=tr("Perfis do DDOCR"), command=lambda: ProfilesDialog(app, parent=self).show()).grid(
            row=7, column=0, columnspan=2, sticky="w", padx=12, pady=(8, 0))
        ttk.Label(r, text=tr("(o que você ensinou ao DDOCR sobre cada jogo)"), foreground=PAL["muted"]).grid(
            row=8, column=0, columnspan=2, sticky="w", padx=12)
        dr = ttk.Frame(r)
        dr.grid(row=9, column=0, columnspan=2, sticky="w", padx=12, pady=(8, 0))
        self.ddocr_btn = ttk.Button(dr, text=tr("Baixar o DDOCR"), command=lambda: self._ddocr_download(False))
        self.ddocr_btn.pack(side="left")
        self._ddocr_refresh()

        # --- Aparência: tema
        a = self.pages["appearance"]
        self.theme = tk.StringVar(value=cfg.get("theme", "auto"))
        now = tr("escuro") if windows_uses_dark() else tr("claro")
        ttk.Label(a, text=tr("Tema:")).grid(row=0, column=0, sticky="w")
        for row, (val, label) in enumerate((("auto", tr("Igual ao Windows (agora: {mode})", mode=now)),
                                            ("light", tr("Claro")), ("dark", tr("Escuro"))), 1):
            ttk.Radiobutton(a, text=label, variable=self.theme, value=val).grid(row=row, column=0, sticky="w",
                                                                              padx=12, pady=(4 if row == 1 else 2, 0))
        self.colorblind = tk.BooleanVar(value=cfg.get("colorblind", False))
        ttk.Checkbutton(a, text=tr("Modo para daltonismo (cores da Color Universal Design, CUDO)"),
                        variable=self.colorblind).grid(row=4, column=0, sticky="w", pady=(14, 0))
        ttk.Label(a, text=tr("Troca as cores que têm significado (gravando, grupos, verdadeiro/falso) por um conjunto\n"
                             "que dá para distinguir em todos os tipos de daltonismo."),
                  foreground=PAL["muted"], justify="left").grid(row=5, column=0, sticky="w", padx=(24, 0))
        ttk.Label(a, text=tr("Vale quando o app reiniciar (ao salvar, ele pergunta se reinicia agora)."),
                  foreground=PAL["muted"]).grid(row=6, column=0, sticky="w", pady=(12, 0))

        # --- Atalhos
        self._build_hotkeys_tab(self.pages["hotkeys"], cfg["hotkeys"])

        bf = self.add_buttons(tr("Salvar"))
        ttk.Label(bf, text=f"{APP_NAME} {APP_VERSION}  ·  {tr(COPYRIGHT)}", foreground=PAL["muted"]).pack(side="left")
        for k in ("<Control-Tab>", "<Control-Next>"):
            self.bind(k, lambda e: (self._step_section(1), "break")[1])
        for k in ("<Control-Shift-Tab>", "<Control-Prior>"):
            self.bind(k, lambda e: (self._step_section(-1), "break")[1])
        self.select_section("general")

    def _trash_refresh(self):
        self.trash_text.set(tr("Agora: {n} macro(s) excluída(s).", n=len(trash_items())))

    def _trash_now(self):
        files = [p for p, _ in trash_items()]
        if not files:
            messagebox.showinfo(APP_NAME, tr("A pasta macros\\trash já está vazia."), parent=self)
            return
        if messagebox.askyesno(APP_NAME, tr("Mandar as {n} macro(s) excluída(s) para a Lixeira do Windows?",
                                            n=len(files)), parent=self):
            if not to_recycle_bin(files):
                messagebox.showerror(APP_NAME, tr("Não consegui mandar tudo para a Lixeira do Windows. Abra a pasta "
                                                  "e veja."), parent=self)
        self._trash_refresh()

    def _ddocr_refresh(self):
        base, langs = ddocr_status()
        ok = base and OCR.language in langs
        self.ddocr_text.set(tr("DDOCR (Tesseract), idioma {lang}: segue o idioma do app.", lang=OCR.language) if ok else
                            tr("O DDOCR não está instalado: ler texto, números, ícones e barras na tela não vai funcionar."))
        self.ddocr_lbl.configure(foreground=PAL["muted"] if ok else PAL["bad_ink"])
        self.ddocr_btn.configure(text=tr("Baixar o DDOCR") if not ok else tr("Baixar outro idioma do DDOCR"))

    def _ddocr_download(self, debug):
        DdocrDownloadDialog(self.app, parent=self, debug=debug).show()
        self._ddocr_refresh()

    def select_section(self, key):
        """Mostra a seção (aceita o nome ou o número, como o antigo notebook.select)."""
        if isinstance(key, int):
            key = self.SECTIONS[key]
        self.current = key
        self.pages[key].tkraise()
        self.band.configure(text=self.names[key].upper())
        for k, lb in self.nav_items.items():
            on = k == key
            lb.configure(bg=PAL["primary"] if on else PAL["panel"], fg=PAL["on_primary"] if on else PAL["ink"])

    select = select_section

    def _step_section(self, d):
        i = self.SECTIONS.index(self.current)
        self.select_section(self.SECTIONS[(i + d) % len(self.SECTIONS)])

    def _nav_hover(self, key, inside):
        if key != self.current:
            self.nav_items[key].configure(bg=PAL["hover"] if inside else PAL["panel"])

    def _show_lang(self):
        code = self.lang.get()
        self.lang_btn.configure(text="  " + LANG_NAMES[code], image=self.flags[code])

    # -- aba Atalhos
    def _build_hotkeys_tab(self, f, current):
        self.hk = {a: dict(current[a]) for a, _ in HOTKEY_ACTIONS}
        self.hk_text = {}
        self.capturing = None
        ttk.Label(f, text=tr("Clique em \"Alterar\" e aperte a tecla (pode usar Ctrl, Shift ou Alt junto)."),
                  ).grid(row=0, column=0, columnspan=3, sticky="w", pady=(0, 8))
        for row, (action, label) in enumerate(HOTKEY_ACTIONS, 1):
            ttk.Label(f, text=label + ":").grid(row=row, column=0, sticky="w", pady=3)
            var = tk.StringVar(value=hotkey_name(self.hk[action]))
            self.hk_text[action] = var
            e = ttk.Entry(f, textvariable=var, width=24, state="readonly")
            e.grid(row=row, column=1, sticky="w", padx=8, pady=3)
            e.bind("<KeyPress>", lambda ev, a=action: self._hk_key(ev, a))
            e.bind("<FocusOut>", lambda ev, a=action: self._hk_stop(a))
            ttk.Button(f, text=tr("Alterar"), command=lambda a=action, w=e: self._hk_start(a, w)).grid(
                row=row, column=2, sticky="w", pady=3)
        n = len(HOTKEY_ACTIONS)
        ttk.Button(f, text=tr("Restaurar padrão"), command=self._hk_defaults).grid(row=n + 1, column=0, columnspan=3, sticky="w", pady=(10, 0))
        ttk.Label(f, foreground=PAL["muted"], justify="left", text=(
            tr("Valem com o app aberto, mesmo em outra janela (se \"Atalhos globais ligados\" estiver marcado).\n"
            "Gravar: enquanto o app está parado, essa tecla não chega aos outros programas.\n"
            "Salvar e Descartar: só são capturadas durante a gravação.\n"
            "Interromper: só é capturado durante a reprodução (funciona mesmo com \"Atalhos globais\" desmarcado).\n"
            "Cronômetros: valem com o app parado ou reproduzindo uma macro (na gravação, não).\n"
            "Teclado numérico: funciona com o Num Lock ligado ou desligado.\n"
            "Não podem ser usados: F1–F12 sozinhas (macros). Esc sozinho, só no Interromper.")
        )).grid(row=n + 2, column=0, columnspan=3, sticky="w", pady=(12, 0))

    def _hk_start(self, action, entry):
        if self.capturing and self.capturing != action:
            self._hk_stop(self.capturing)
        self.capturing = action
        # no Interromper o Esc pode ser a tecla escolhida; cancelar = clicar fora
        self.hk_text[action].set(tr("Aperte a tecla  ") + (tr("(clique fora cancela)") if action == "stop"
                                                       else tr("(Esc cancela)")))
        entry.focus_set()

    def _hk_stop(self, action):
        if self.capturing == action:
            self.capturing = None
            self.hk_text[action].set(hotkey_name(self.hk[action]))

    def _hk_key(self, ev, action):
        if self.capturing != action:
            return None
        if ev.keysym == "Escape" and action != "stop":
            self._hk_stop(action)
            return "break"
        vk = TK_KP_VK.get(ev.keysym, TK_KEYSYM_VK.get(ev.keysym, ev.keycode))
        if not vk or vk in ALL_MOD_VKS or not 0 < vk < 255:
            return "break"  # só modificador: espera a tecla principal
        ctrl, shift, alt, win = InputHooks._mods()
        self.hk[action] = {"vk": vk, "ctrl": ctrl, "shift": shift, "alt": alt, "win": win}
        self.capturing = None
        self.hk_text[action].set(hotkey_name(self.hk[action]))
        return "break"

    def _hk_defaults(self):
        self.capturing = None
        self.hk = validate_hotkeys(DEFAULT_HOTKEYS)
        for a, _ in HOTKEY_ACTIONS:
            self.hk_text[a].set(hotkey_name(self.hk[a]))

    def apply(self):
        try:
            hotkeys = validate_hotkeys(self.hk)
        except ValueError:
            self.select_section("hotkeys")
            raise
        return {"clicks_only": self.mode.get() == "clicks",
                "min_move_ms": _to_int(self.min_move.get(), tr("Intervalo mínimo"), 0, 1000),
                "minimize_on_button": self.minimize.get(),
                "beep": self.beep.get(),
                "hotkeys": hotkeys,
                "lang": self.lang.get(),
                "theme": self.theme.get(),
                "colorblind": self.colorblind.get(),
                "trash_remind": self.trash_remind.get()}


# ---------------------------------------------------------------------------
# Tutorial: janela do app. O conteúdo vem do docs\tutorial.html (inglês) ou docs\tutorial.pt.html (português)
# ---------------------------------------------------------------------------
TUTORIAL_PATH = os.path.join(BASE_DIR, "docs", "tutorial.html")
TUTORIAL_FILES = {"en": "tutorial.html", "pt": "tutorial.pt.html"}


def tutorial_path(lang=None):
    """Arquivo do tutorial no idioma do app (sem a tradução, cai no inglês)."""
    p = os.path.join(BASE_DIR, "docs", TUTORIAL_FILES.get(lang or LANG, "tutorial.html"))
    return p if os.path.exists(p) else TUTORIAL_PATH
TUT_NAVY = "#2E529E"
# Paletas do Tutorial (leitura): clara e escura, conforme o app. tut_set_palette() troca antes de abrir a janela.
TUT_LIGHT = {
    "TUT_INK": "#1c2433", "TUT_MUTED": "#4f5868", "TUT_ROW": "#f4f6f9", "TUT_BG": "#ffffff", "TUT_CODE": "#eef0f4",
    "TUT_KBD_BG": "#e4e8ef", "TUT_KBD_INK": "#2E529E", "TUT_FIG_LINE": "#d3d8e0",
    # cada aba (TL;DR, 1, 2, 3, 4): (preenchimento, tom claro, texto sobre o preenchimento, cor de texto no fundo)
    "TUT_COLORS": (("#ffc93c", "#fff4d6", "#13233f", "#13233f"), ("#0f766e", "#e2f1ee", "#ffffff", "#0f766e"),
                   ("#b45309", "#fbede0", "#ffffff", "#b45309"), ("#6d28d9", "#eee7fb", "#ffffff", "#6d28d9"),
                   ("#be185d", "#fbe6ee", "#ffffff", "#be185d")),
    "TUT_BOXES": {"note": "#e8eef8", "tip": "#e5f3ea", "warn": "#fcefd9"},
}
TUT_DARK = {
    "TUT_INK": "#E6EAF1", "TUT_MUTED": "#A3ACBC", "TUT_ROW": "#222733", "TUT_BG": "#1B1F27", "TUT_CODE": "#2A303C",
    "TUT_KBD_BG": "#2A3346", "TUT_KBD_INK": "#DCE4F5", "TUT_FIG_LINE": "#333A48",
    "TUT_COLORS": (("#ffc93c", "#3A3220", "#13233f", "#FFC93C"), ("#0f766e", "#173430", "#ffffff", "#5FC9B8"),
                   ("#b45309", "#3A2A1C", "#ffffff", "#F0A35E"), ("#6d28d9", "#2B2340", "#ffffff", "#B9A2F7"),
                   ("#be185d", "#3A1E2C", "#ffffff", "#F28CB5")),
    "TUT_BOXES": {"note": "#1E2A40", "tip": "#1B2E24", "warn": "#33291A"},
}
globals().update(TUT_LIGHT)


def tut_set_palette(dark):
    """Tutorial no mesmo modo do app (claro/escuro)."""
    globals().update(TUT_DARK if dark else TUT_LIGHT)


TUT_READ_W = 720        # largura da coluna de leitura (px)
TUT_RAIL_W = 236        # coluna das seções, à esquerda (px)
_TUT_VOID = {"img", "br", "meta", "link", "hr", "input", "source"}


class _TutNode:
    __slots__ = ("tag", "attrs", "kids", "parent")

    def __init__(self, tag, attrs=(), parent=None):
        self.tag, self.attrs, self.kids, self.parent = tag, dict(attrs), [], parent

    def cls(self):
        return (self.attrs.get("class") or "").split()

    def text(self):
        return "".join(k if isinstance(k, str) else k.text() for k in self.kids)

    def elements(self, tag=None):
        return [k for k in self.kids if not isinstance(k, str) and (tag is None or k.tag == tag)]

    def walk(self):
        for k in self.kids:
            if not isinstance(k, str):
                yield k
                yield from k.walk()


class _TutBuilder(html.parser.HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.root = _TutNode("root")
        self.cur = self.root

    def handle_starttag(self, tag, attrs):
        n = _TutNode(tag, attrs, self.cur)
        self.cur.kids.append(n)
        if tag not in _TUT_VOID:
            self.cur = n

    def handle_startendtag(self, tag, attrs):
        self.cur.kids.append(_TutNode(tag, attrs, self.cur))

    def handle_endtag(self, tag):
        n = self.cur
        while n is not None and n.tag != tag:
            n = n.parent
        if n is not None and n.parent is not None:
            self.cur = n.parent

    def handle_data(self, data):
        if self.cur.tag not in ("style", "script", "title"):
            self.cur.kids.append(data)


def _tut_clean(s):
    return re.sub(r"\s+", " ", s).strip()


def parse_tutorial(path=None):
    """Lê o tutorial.html e devolve as abas: [{"id", "tab", "title", "sub", "nodes"}], com o TL;DR primeiro.
    Também devolve "anchors" (id → número da aba) e "intro" (1º parágrafo do cabeçalho)."""
    path = path or tutorial_path()
    with open(path, encoding="utf-8") as f:
        b = _TutBuilder()
        b.feed(f.read())
        b.close()
    main = next((n for n in b.root.walk() if n.tag == "main"), None)
    if main is None:
        raise ValueError("tutorial.html: <main> not found")
    intro, parts, cur = None, [], None
    for k in main.elements():
        if k.tag == "header":
            ps = [p for p in k.walk() if p.tag == "p"]
            intro = ps[0] if ps else None
        elif k.tag == "h2" and "part" in k.cls():
            title = re.sub(r"^(?:Part|Parte)\s+\d+\s*[—–-]\s*", "", _tut_clean(k.text()))
            cur = {"id": k.attrs.get("id", ""), "tab": k.attrs.get("data-tab") or title,
                   "title": k.attrs.get("data-heading") or title, "sub": None, "nodes": []}
            parts.append(cur)
        elif cur is None or (k.tag == "p" and "back" in k.cls()) or k.tag == "footer":
            continue
        elif k.tag == "p" and "part-sub" in k.cls() and not cur["nodes"]:
            cur["sub"] = k
        else:
            cur["nodes"].append(k)
    if len(parts) < 2:
        raise ValueError("tutorial.html: parts not found")
    tl = next((p for p in parts if "TL;DR" in p["tab"]), parts[-1])
    parts.remove(tl)
    parts.insert(0, tl)
    if tl["sub"] is None:
        tl["sub"] = intro
    anchors = {}
    for i, p in enumerate(parts):
        if p["id"]:
            anchors[p["id"]] = i
        for n in p["nodes"]:
            for m in [n] + list(n.walk()):
                if m.attrs.get("id"):
                    anchors[m.attrs["id"]] = i
    return {"tabs": parts, "anchors": anchors, "base": os.path.dirname(os.path.abspath(path))}


class _TutRenderer:
    """Escreve uma aba num tk.Text: títulos, listas, tabelas, caixas, figuras e links."""

    def __init__(self, win, text, index):
        self.win, self.t, self.i = win, text, index
        self.fill, self.tint, self.on_fill, self.color = TUT_COLORS[index % len(TUT_COLORS)]
        self.figures = []      # (canvas, imagem inteira, badges) — redesenhados quando a largura muda
        self.f = win.fonts
        self.at_start, self.last_space = True, False
        self.n_links = self.n_tables = 0
        self._tags = set()
        t = text
        t.tag_configure("h1", font=self.f["h1"], foreground=self.color, spacing3=2)
        t.tag_configure("sub", font=self.f["sub"], foreground=TUT_MUTED, spacing3=6)
        t.tag_configure("h3", font=self.f["h3"], foreground=TUT_INK, spacing1=26, spacing3=8)
        t.tag_configure("h4", font=self.f["h4"], foreground=TUT_INK, spacing1=14, spacing3=4)
        t.tag_configure("p", spacing3=10)
        t.tag_configure("cap", font=self.f["cap"], foreground=TUT_MUTED, spacing1=6, spacing3=18)
        t.tag_configure("gap", font=self.f["tiny"], spacing3=10)
        t.tag_configure("b", font=self.f["b"])
        t.tag_configure("i", font=self.f["i"])
        t.tag_configure("ui", font=self.f["ui"])
        t.tag_configure("code", font=self.f["code"], background=TUT_CODE)
        t.tag_configure("kbd", font=self.f["kbd"], background=TUT_KBD_BG, foreground=TUT_KBD_INK)
        t.tag_configure("num", font=self.f["num"], foreground=self.color)
        t.tag_configure("bullet", font=self.f["num"], foreground=self.color)
        t.tag_configure("link", foreground=self.color, underline=True)
        t.tag_configure("th", font=self.f["th"], foreground=TUT_INK, background=self.tint,
                        lmargincolor=self.tint, spacing1=6, spacing3=6)
        t.tag_configure("tr0", background=TUT_BG, spacing1=5, spacing3=5)
        t.tag_configure("tr1", background=TUT_ROW, lmargincolor=TUT_ROW, spacing1=5, spacing3=5)
        t.tag_configure("lbl", font=self.f["lbl"], foreground=TUT_MUTED)
        t.tag_configure("chip", font=self.f["tab"], foreground="#ffffff")
        for k, bg in TUT_BOXES.items():
            t.tag_configure("box_" + k, background=bg, lmargin1=16, lmargin2=16, rmargin=16,
                            lmargincolor=bg, rmargincolor=bg)
        t.tag_configure("box_tldr", background=self.tint, lmargin1=16, lmargin2=16, rmargin=16,
                        lmargincolor=self.tint, rmargincolor=self.tint)
        t.tag_configure("pad", font=self.f["tiny"])
        # linha da tabela que continua embaixo (célula com <br>): sem o espaço entre as duas linhas
        t.tag_configure("row_more", spacing3=0)
        t.tag_configure("row_cont", spacing1=0)
        for tg in ("code", "kbd", "sel"):       # fundo da tecla/código por cima do fundo da linha
            t.tag_raise(tg)

    # ------------------------------------------------------------ texto
    def _ins(self, s, tags):
        s = re.sub(r"\s+", " ", s)
        if self.at_start or self.last_space:
            s = s.lstrip(" ")
        if not s:
            return
        self.t.insert("end", s, tags)
        self.at_start, self.last_space = False, s.endswith(" ")

    def _raw(self, s, tags):
        self.t.insert("end", s, tags)
        self.at_start, self.last_space = False, s.endswith(" ")

    def _nl(self, tags=()):
        self.t.insert("end", "\n", tags)
        self.at_start, self.last_space = True, False

    def _tag(self, name, **opts):
        if name not in self._tags:
            self.t.tag_configure(name, **opts)
            self._tags.add(name)
        return name

    def _mark(self, n):
        a = n.attrs.get("id")
        if a:
            self.t.mark_set("a_" + a, "end-1c")
            self.t.mark_gravity("a_" + a, "left")

    def inline(self, n, ctx, extra=()):
        for k in n.kids:
            if isinstance(k, str):
                self._ins(k, ctx + extra)
                continue
            tag, c = k.tag, k.cls()
            if tag in ("strong", "b"):
                self.inline(k, ctx, extra + ("b",))
            elif tag in ("em", "i"):
                self.inline(k, ctx, extra + ("i",))
            elif tag == "code":
                self.inline(k, ctx, extra + ("code",))
            elif tag == "kbd":
                self._raw("\u2002" + _tut_clean(k.text()) + "\u2002", ctx + extra + ("kbd",))
            elif tag == "span" and "ui" in c:
                self.inline(k, ctx, extra + ("ui",))
            elif tag == "a":
                href = k.attrs.get("href", "")
                self.n_links += 1
                lt = self._tag(f"lk{self.n_links}")
                target = href[1:] if href.startswith("#") else None
                self.t.tag_bind(lt, "<Button-1>", lambda e, a=target: self.win.go(a))
                self.t.tag_bind(lt, "<Enter>", lambda e: self.t.configure(cursor="hand2"))
                self.t.tag_bind(lt, "<Leave>", lambda e: self.t.configure(cursor="arrow"))
                self.inline(k, ctx, extra + ("link", lt))
            elif tag == "br":
                self._nl(ctx)
            else:
                self.inline(k, ctx, extra)

    # ------------------------------------------------------------ blocos
    def heading(self, title, sub):
        self._ins(title, ("h1",))
        self._nl(("h1",))
        if sub is not None:
            self.inline(sub, ("sub",))
            self._nl(("sub",))

    def blocks(self, nodes, ctx=()):
        for n in nodes:
            if not isinstance(n, str):
                self.block(n, ctx)

    def block(self, n, ctx=()):
        tag, c = n.tag, n.cls()
        if tag == "p":
            self._mark(n)
            self.inline(n, ctx + ("p",))
            self._nl(ctx + ("p",))
        elif tag in ("h3", "h4"):
            self._mark(n)
            self.inline(n, (tag,))
            self._nl((tag,))
        elif tag in ("ol", "ul"):
            self.list(n, ctx)
        elif tag == "div" and set(c) & set(TUT_BOXES):
            box = "box_" + next(k for k in TUT_BOXES if k in c)
            self._nl((box, "pad"))
            self.inline(n, (box,))
            self._nl((box,))
            self._nl((box, "pad"))
            self._nl(("gap",))
        elif tag == "div" and "tldr" in c:
            self._nl(("box_tldr", "pad"))
            self.blocks(n.kids, ("box_tldr",))
            self._nl(("box_tldr", "pad"))
            self._nl(("gap",))
        elif tag == "figure":
            self.figure(n)
        elif tag == "table":
            self.table(n)
        elif tag in ("header", "nav", "style", "script"):
            return
        else:
            self._mark(n)
            self.blocks(n.kids, ctx)

    def list(self, n, ctx):
        ordered = n.tag == "ol"
        items = n.elements("li")
        lm = 18 if "box_tldr" not in ctx else 30
        w = self.f["num"].measure(f"{len(items)}.") + 12 if ordered else self.f["num"].measure("•") + 12
        lt = self._tag(f"li_{lm}_{w}", lmargin1=lm, lmargin2=lm + w, tabs=(lm + w,), spacing3=6)
        for k, li in enumerate(items, 1):
            self._raw(f"{k}." if ordered else "•", ctx + (lt, "num" if ordered else "bullet"))
            self._raw("\t", ctx + (lt,))
            self.at_start = True
            self.inline(li, ctx + (lt,))
            self._nl(ctx + (lt,))
        if not ctx:
            self._nl(("gap",))

    def table(self, n):
        rows = [tr for tr in n.walk() if tr.tag == "tr"]
        cells = [[c for c in tr.elements() if c.tag in ("td", "th")] for tr in rows]
        cells = [r for r in cells if r]
        if not cells:
            return
        head = cells[0] if rows[0].parent is not None and rows[0].parent.tag == "thead" else None
        body = cells[1:] if head else cells
        ncol = max(len(r) for r in cells)
        pad = 12
        fb, fh = self.f["body"], self.f["th"]

        def cell_w(node):
            """Largura da linha mais larga da célula, como ela é desenhada (teclas com o espaço de cada lado;
            <br> começa outra linha)."""
            best = [0, 0]

            def walk(n):
                for k in n.kids:
                    if isinstance(k, str):
                        best[1] += fb.measure(re.sub(r"\s+", " ", k))
                    elif k.tag == "kbd":
                        best[1] += self.f["kbd"].measure(" " + _tut_clean(k.text()) + " ")
                    elif k.tag == "br":
                        best[0], best[1] = max(best), 0
                    else:
                        walk(k)

            walk(node)
            return max(best)

        def width(col):
            ws = [cell_w(r[col]) for r in body if len(r) > col]
            if head and len(head) > col:
                ws.append(fh.measure(_tut_clean(head[col].text())))
            return max(ws or [0]) + 24

        self.n_tables += 1
        c1 = pad + min(width(0), 320 if ncol <= 2 else 250)   # 2 colunas: a 1ª pode ser mais larga
        tabular = ncol <= 2
        stops = (c1,)
        if ncol == 3:
            c2 = c1 + width(1)
            long1 = any(cell_w(r[0]) > c1 - pad - 10 for r in body)
            tabular = c2 + 230 <= TUT_READ_W and not long1
            stops = (c1, c2)
        if tabular:
            tt = self._tag(f"tbl{self.n_tables}", lmargin1=pad, lmargin2=stops[-1], tabs=stops, rmargin=8)
            if head:
                self._row(head, ("th", tt), c1 - pad - 10, lambda c: fh.measure(_tut_clean(c.text())))
            for k, r in enumerate(body):
                self._row(r, (f"tr{k % 2}", tt), c1 - pad - 10, cell_w)
        else:
            tt = self._tag(f"tbl{self.n_tables}", lmargin1=pad, lmargin2=pad + 18, rmargin=8)
            names = [_tut_clean(h.text()) for h in head] if head else [""] * ncol
            for k, r in enumerate(body):
                rt = (f"tr{k % 2}", tt)
                self.at_start = True
                self.inline(r[0], rt, ("b",))
                self._nl(rt)
                for j in range(1, len(r)):
                    self._raw(" " * 4, rt)
                    if names[j]:
                        self._raw(names[j] + ":  ", rt + ("lbl",))
                    self.at_start = True
                    self.inline(r[j], rt)
                    self._nl(rt)
        self._nl(("gap",))

    @staticmethod
    def _split_br(node):
        """Partes da célula separadas por <br> (cada parte vira um _TutNode "span")."""
        parts = [_TutNode("span")]
        for k in node.kids:
            if not isinstance(k, str) and k.tag == "br":
                parts.append(_TutNode("span"))
            else:
                parts[-1].kids.append(k)
        return parts

    def _row(self, r, tags, room, measure):
        """Uma linha da tabela. Se a 1ª célula ocupa mais de uma linha, as linhas ficam juntas
        (row_more / row_cont tiram o espaço entre elas)."""
        first = self._split_br(r[0]) if r else []
        lines = []                              # cada item: lista de (célula, separar_com_tab)
        if len(r) > 1 and len(first) == 1 and measure(r[0]) > room:
            lines = [[(r[0], False)], [(c, True) for c in r[1:]]]     # 1ª coluna longa: resto embaixo
        elif first:
            lines = [[(first[0], False)] + [(c, True) for c in r[1:]]] + [[(p, False)] for p in first[1:]]
        for k, line in enumerate(lines):
            lt = tags + (("row_more",) if k < len(lines) - 1 else ()) + (("row_cont",) if k else ())
            for cell, tab in line:
                if tab:
                    self._raw("\t", lt)
                self.at_start = True
                self.inline(cell, lt)
            self._nl(lt)

    def figure(self, n):
        imgs = [m for m in n.walk() if m.tag == "img"]
        badges = [m for m in n.walk() if m.tag == "span" and "badge" in m.cls()]
        cap = next((m for m in n.walk() if m.tag == "figcaption"), None)
        for img in imgs:
            src = img.attrs.get("src", "")
            if PAL.get("dark") and img.parent is not None and img.parent.tag == "picture":
                # <picture><source media="(prefers-color-scheme: dark)" srcset="escuro"><img src="claro">
                dark = next((m for m in img.parent.elements("source")
                             if "dark" in (m.attrs.get("media") or "") and m.attrs.get("srcset")), None)
                if dark is not None:
                    src = dark.attrs["srcset"].split()[0]
            path = os.path.join(self.win.data["base"], *src.split("/"))
            ph = self.win.load_image(path)
            if ph is None:
                self._ins(tr("[imagem não encontrada: {src}]", src=src), ("cap",))
                self._nl(("cap",))
                continue
            full = ph[0]
            spots = []
            for bdg in badges:
                st = bdg.attrs.get("style", "")
                mx = re.search(r"--x:\s*([\d.]+)%", st)
                my = re.search(r"--y:\s*([\d.]+)%", st)
                if mx and my:
                    spots.append((float(mx.group(1)) / 100, float(my.group(1)) / 100, _tut_clean(bdg.text())))
            cv = tk.Canvas(self.t, bg=TUT_BG, highlightthickness=1, highlightbackground=TUT_FIG_LINE, bd=0,
                           cursor="hand2")
            fig = [cv, full, spots, 0]
            self.figures.append(fig)
            self.draw_figure(fig, TUT_READ_W - 20)
            alt = img.attrs.get("alt", "")
            cv.bind("<Button-1>", lambda e, im=full, a=alt: self.win.zoom(im, a))
            cv.bind("<MouseWheel>", self.win.wheel)
            self.t.window_create("end", window=cv, padx=0, pady=4)
            self.at_start = False
            self._nl(("p",))
        if cap is not None:
            self.inline(cap, ("cap",))
            self._nl(("cap",))

    def draw_figure(self, fig, avail):
        """Desenha o print no maior tamanho inteiro (1/1, 1/2, 1/3) que cabe em avail px, com os números."""
        cv, full, spots, old_k = fig
        k = max(1, math.ceil(full.width() / max(120, avail)))
        if k == old_k:
            return
        fig[3] = k
        small = self.win.scaled(full, k)
        w, h = small.width(), small.height()
        cv.delete("all")
        cv.configure(width=w, height=h)
        cv.create_image(1, 1, image=small, anchor="nw")
        r = 12 if k <= 2 else 10
        for fx, fy, label in spots:
            x, y = 1 + fx * w, 1 + fy * h
            cv.create_oval(x - r, y - r, x + r, y + r, fill=self.fill, outline="#ffffff", width=2)
            cv.create_text(x, y + 1, text=label, fill=self.on_fill, font=self.f["badge"])

    def footer(self, text):
        self.t.tag_configure("foot", font=self.f["cap"], foreground=TUT_MUTED, spacing1=28)
        self._ins(text, ("foot",))
        self._nl(("foot",))

    def go_further(self, tabs):
        """Fim da aba TL;DR: as outras abas, com a cor e a descrição de cada uma."""
        self._ins(tr("Continue lendo"), ("h3",))
        self._nl(("h3",))
        for i, p in enumerate(tabs):
            if i == 0:
                continue
            fill, _, on_fill, _ = TUT_COLORS[i % len(TUT_COLORS)]
            chip = self._tag(f"chip{i}", background=fill, foreground=on_fill)
            lt = self._tag(f"go{i}")
            self.t.tag_bind(lt, "<Button-1>", lambda e, k=i: self.win.show(k))
            self.t.tag_bind(lt, "<Enter>", lambda e: self.t.configure(cursor="hand2"))
            self.t.tag_bind(lt, "<Leave>", lambda e: self.t.configure(cursor="arrow"))
            row = self._tag("gorow", spacing1=10, lmargin1=0, lmargin2=44, tabs=(44,))
            label = re.sub(r"^\d+\s*·\s*", "", p["tab"])
            self._raw(f"  {i}  ", (row, "chip", chip, lt))
            self._raw("\t", (row,))
            self._raw(label, (row, "b", "link", lt))
            self._nl((row,))
            if p["sub"] is not None:
                st = self._tag("gosub", lmargin1=44, lmargin2=44, foreground=TUT_MUTED)
                self.at_start = True
                self.inline(p["sub"], (st,))
                self._nl((st,))


def tutorial_geometry(sw, sh, rx, ry, rw, rh):
    """(largura, altura, x, y) da janela Tutorial. rx, ry = canto da moldura do app; rw, rh = área interna.
    Fica no mesmo topo e com a mesma altura do app (limitada à tela)."""
    w = min(900 + TUT_RAIL_W, sw - 40)
    h = max(420, min(rh, sh - 80))
    x = rx + rw + 24 if rx + rw + 24 + w <= sw else max(0, min(sw - w, rx + (rw - w) // 2))
    y = max(0, min(ry, sh - h - 70))
    return w, h, x, y


class TutorialWindow(tk.Toplevel):
    """Janela "Tutorial": abas TL;DR / 1 / 2 / 3 / 4 com o conteúdo do docs\\tutorial.html."""

    def __init__(self, app, data):
        super().__init__(app.root)
        self.app, self.data = app, data
        self.fixed_size = True
        self.withdraw()
        self.title(f"Tutorial — {APP_NAME} {APP_VERSION}")
        self.configure(bg=TUT_BG)
        self.minsize(860, 420)
        self._images = {}
        self._zoom = None
        fam = set(tkfont.families(self))

        def pick(*names):
            return next((n for n in names if n in fam), "Segoe UI")

        disp = pick("Bahnschrift SemiBold", "Bahnschrift", "Segoe UI Semibold")
        cond = pick("Bahnschrift SemiBold SemiConden", "Bahnschrift SemiBold", "Segoe UI Semibold")
        body = pick("Segoe UI")
        semi = pick("Segoe UI Semibold", "Segoe UI")
        mono = pick("Consolas", "Cascadia Mono", "Courier New")
        F = lambda fa, sz, *st: tkfont.Font(self, family=fa, size=sz, weight="bold" if "bold" in st else "normal",
                                             slant="italic" if "italic" in st else "roman")
        self.fonts = {"body": F(body, 11), "b": F(body, 11, "bold"), "i": F(body, 11, "italic"),
                      "ui": F(semi, 11), "code": F(mono, 10), "kbd": F(mono, 10, "bold"), "num": F(disp, 11),
                      "h1": F(disp, 24), "sub": F(body, 12), "h3": F(disp, 16), "h4": F(disp, 12),
                      "th": F(disp, 10), "cap": F(body, 10), "lbl": F(disp, 10), "tiny": F(body, 4),
                      "tab": F(cond, 11), "mast": F(disp, 17), "mast2": F(body, 10), "badge": F(disp, 10),
                      "nav": F(body, 10), "navb": F(semi, 10)}

        mast = tk.Frame(self, bg=TUT_NAVY)
        mast.pack(fill="x")
        tk.Label(mast, text=APP_NAME, font=self.fonts["mast"], bg=TUT_NAVY, fg="#ffffff").pack(
            side="left", padx=(24, 10), pady=(14, 12))
        tk.Label(mast, text="Tutorial", font=self.fonts["mast2"], bg=TUT_NAVY, fg="#DCE4F5").pack(
            side="left", pady=(18, 12))
        tk.Label(mast, text=tr("Ctrl+Tab próxima aba  ·  Esc fecha"), font=self.fonts["mast2"], bg=TUT_NAVY,
                 fg="#DCE4F5").pack(side="right", padx=24, pady=(18, 12))

        self.bar = tk.Frame(self, bg=TUT_NAVY)             # abas em cima
        self.bar.pack(fill="x")
        self.tabs = []
        for i, p in enumerate(data["tabs"]):
            color, tint = TUT_COLORS[i % len(TUT_COLORS)][:2]
            fr = tk.Frame(self.bar, bg=tint, cursor="hand2")
            fr.pack(side="left", padx=(24 if i == 0 else 2, 0))
            lb = tk.Label(fr, text=p["tab"], font=self.fonts["tab"], bg=tint, fg=TUT_INK, padx=14, pady=7,
                          cursor="hand2")
            lb.pack(fill="x")
            stripe = tk.Frame(fr, bg=color, height=4)
            stripe.pack(fill="x", side="bottom")
            for w in (fr, lb):
                w.bind("<Button-1>", lambda e, k=i: self.show(k))
            self.tabs.append((fr, lb, stripe))

        mainf = tk.Frame(self, bg=TUT_BG)
        mainf.pack(fill="both", expand=True)
        self._build_rail(mainf, data["tabs"])
        self.rail_line = tk.Frame(mainf, bg=TUT_FIG_LINE, width=1)
        self.rail_line.pack(side="left", fill="y")
        self.body = tk.Frame(mainf, bg=TUT_BG)
        self.body.pack(side="left", fill="both", expand=True)
        self.pages = []
        self.renderers = []
        for i, p in enumerate(data["tabs"]):
            pg = tk.Frame(self.body, bg=TUT_BG)
            tint, color = TUT_COLORS[i % len(TUT_COLORS)][1::2]
            t = tk.Text(pg, wrap="word", bg=TUT_BG, fg=TUT_INK, font=self.fonts["body"], relief="flat", bd=0,
                        padx=32, pady=22, spacing2=3, cursor="arrow", insertwidth=0, highlightthickness=0,
                        selectbackground=color, selectforeground="#ffffff", inactiveselectbackground=tint,
                        takefocus=1)
            sb = ttk.Scrollbar(pg, orient="vertical", command=t.yview)
            t.configure(yscrollcommand=lambda f, l, sb=sb, k=i: (sb.set(f, l), self._spy(k)))
            sb.pack(side="right", fill="y")
            t.pack(side="left", fill="both", expand=True)
            r = _TutRenderer(self, t, i)
            r.heading(p["title"], p["sub"])
            r.blocks(p["nodes"])
            if i == 0:
                r.go_further(data["tabs"])
                r.footer(tr(COPYRIGHT))
            t.configure(state="disabled")
            t.bind("<Configure>", self._fit_column)
            for seq, cmd in (("<Up>", lambda e, t=t: t.yview_scroll(-3, "units")),
                             ("<Down>", lambda e, t=t: t.yview_scroll(3, "units")),
                             ("<Prior>", lambda e, t=t: t.yview_scroll(-1, "pages")),
                             ("<Next>", lambda e, t=t: t.yview_scroll(1, "pages")),
                             ("<Home>", lambda e, t=t: t.yview_moveto(0)),
                             ("<End>", lambda e, t=t: t.yview_moveto(1))):
                t.bind(seq, lambda e, c=cmd: (c(e), "break")[1])
            self.pages.append((pg, t))
            self.renderers.append(r)

        self.current = None
        self.bind("<Escape>", lambda e: self.destroy())
        self.bind("<Control-Tab>", lambda e: (self.show((self.current + 1) % len(self.pages)), "break")[1])
        self.bind("<Control-Shift-Tab>", lambda e: (self.show((self.current - 1) % len(self.pages)), "break")[1])
        self.bind("<Control-Next>", lambda e: (self.show((self.current + 1) % len(self.pages)), "break")[1])
        self.bind("<Control-Prior>", lambda e: (self.show((self.current - 1) % len(self.pages)), "break")[1])
        for seq in ("<Control-z>", "<Control-Z>", "<Control-y>", "<Control-Y>"):
            self.bind(seq, lambda e: "break")   # não desfaz nada no editor de macros por trás
        self.show(0)
        self._place()
        self.deiconify()
        self.after_idle(lambda: self.pages[self.current][1].focus_set())

    # ------------------------------------------------------------ apoio
    def load_image(self, path):
        """(imagem inteira,) ou None. As versões reduzidas saem de scaled()."""
        if path in self._images:
            return self._images[path]
        try:
            res = (tk.PhotoImage(master=self, file=path),)
        except (tk.TclError, OSError):
            res = None
        self._images[path] = res
        return res

    def scaled(self, full, k):
        """Imagem reduzida 1/k (guardada para o Tk não descartar)."""
        if k <= 1:
            return full
        key = (str(full), k)
        if key not in self._images:
            self._images[key] = full.subsample(k)
        return self._images[key]

    def _fit_column(self, ev):
        """Centraliza a coluna de leitura e ajusta os prints à largura disponível."""
        t = ev.widget
        px = max(24, (ev.width - TUT_READ_W) // 2)
        if int(t.cget("padx")) != px:
            t.configure(padx=px)
        avail = min(TUT_READ_W, ev.width - 2 * px) - 8
        for p, r in zip(self.pages, self.renderers):
            if p[1] is t:
                for fig in r.figures:
                    r.draw_figure(fig, avail)

    def wheel(self, ev):
        self.pages[self.current][1].yview_scroll(int(-ev.delta / 120) * 4, "units")
        return "break"

    def _place(self):
        """Mesma altura e mesmo topo da janela do app; ao lado dela se couber, senão centralizada sobre ela."""
        self.update_idletasks()
        w, h, x, y = tutorial_geometry(self.winfo_screenwidth(), self.winfo_screenheight(),
                                       self.app.root.winfo_x(), self.app.root.winfo_y(),
                                       self.app.root.winfo_width(), self.app.root.winfo_height())
        self.geometry(f"{w}x{h}+{x}+{y}")

    # ------------------------------------------------------------ coluna das seções
    def _build_rail(self, parent, tabs):
        """À esquerda, só as seções da aba aberta (o nome da aba em cima). Aba sem seções: sem coluna."""
        holder = tk.Frame(parent, bg=TUT_ROW, width=TUT_RAIL_W)
        holder.pack(side="left", fill="y")
        holder.pack_propagate(False)
        self.rail_holder = holder
        head = tk.Frame(holder, bg=TUT_ROW)
        head.pack(fill="x", pady=(12, 4))
        self.rail_chip = tk.Label(head, font=self.fonts["tab"], padx=7, pady=2)
        self.rail_chip.pack(side="left", padx=(14, 8))
        self.rail_name = tk.Label(head, font=self.fonts["tab"], bg=TUT_ROW, fg=TUT_INK, anchor="w", justify="left",
                                  wraplength=TUT_RAIL_W - 90)
        self.rail_name.pack(side="left", fill="x", expand=True, padx=(0, 10))
        cv = tk.Canvas(holder, bg=TUT_ROW, highlightthickness=0, bd=0, width=TUT_RAIL_W)
        cv.pack(fill="both", expand=True)
        inner = tk.Frame(cv, bg=TUT_ROW)
        win = cv.create_window(0, 0, anchor="nw", window=inner, width=TUT_RAIL_W)
        inner.bind("<Configure>", lambda e: cv.configure(scrollregion=(0, 0, TUT_RAIL_W, e.height)))
        cv.bind("<Configure>", lambda e: cv.itemconfigure(win, width=e.width))

        def wheel(e):
            if inner.winfo_reqheight() > cv.winfo_height():
                cv.yview_scroll(int(-e.delta / 120) * 2, "units")
            return "break"
        self.rail_cv, self.rail_inner = cv, inner
        self.rail_secs, self.sections = [], []
        for i, p in enumerate(tabs):
            secs = tk.Frame(inner, bg=TUT_ROW)
            items = []
            for n in p["nodes"]:
                for m in [n] + list(n.walk()):
                    if m.tag == "h3" and m.attrs.get("id"):
                        sid = m.attrs["id"]
                        it = tk.Label(secs, text=_tut_clean(m.text()), font=self.fonts["nav"], bg=TUT_ROW,
                                      fg=TUT_MUTED, anchor="w", justify="left", padx=10, pady=4,
                                      wraplength=TUT_RAIL_W - 40, cursor="hand2")
                        it.pack(fill="x", padx=(14, 10))
                        it.bind("<Button-1>", lambda e, a=sid: self.go(a))
                        it.bind("<Enter>", lambda e, w=it: w.configure(fg=TUT_INK) if w.cget("font") != str(self.fonts["navb"]) else None)
                        it.bind("<Leave>", lambda e, k=i, a=sid: self._paint_sec(k, a))
                        it.bind("<MouseWheel>", wheel)
                        items.append((sid, it))
            self.rail_secs.append(secs)
            self.sections.append(items)
        for w in (cv, inner, holder, head, self.rail_chip, self.rail_name):
            w.bind("<MouseWheel>", wheel)
        self.active_sec = {}

    def _paint_sec(self, k, sid):
        fill, tint, on_fill, txt = TUT_COLORS[k % len(TUT_COLORS)]
        on = self.active_sec.get(k) == sid
        for a, it in self.sections[k]:
            if a == sid:
                it.configure(bg=tint if on else TUT_ROW, fg=TUT_INK if on else TUT_MUTED,
                             font=self.fonts["navb"] if on else self.fonts["nav"])

    def _spy(self, k):
        """Marca na coluna a seção que está no alto da página."""
        if k != self.current or not self.sections[k]:
            return
        t = self.pages[k][1]
        try:
            top = t.index(f"@0,{max(30, t.winfo_height() // 5)}")
        except tk.TclError:
            return
        marks = set(t.mark_names())
        cur = None
        for sid, _ in self.sections[k]:
            m = "a_" + sid
            if m in marks and t.compare(m, "<=", top):
                cur = sid
        if t.yview()[1] >= 0.999:                 # fim da página: a última seção que aparece na tela
            bottom = t.index(f"@0,{t.winfo_height()}")
            for sid, _ in self.sections[k]:
                m = "a_" + sid
                if m in marks and t.compare(m, "<=", bottom):
                    cur = sid
        if cur is None:
            cur = self.sections[k][0][0] if t.yview()[0] > 0.02 else None
        old = self.active_sec.get(k)
        if cur != old:
            self.active_sec[k] = cur
            if old:
                self._paint_sec(k, old)
            if cur:
                self._paint_sec(k, cur)
                self._rail_see(dict(self.sections[k])[cur])

    def _rail_see(self, w):
        """Rola a coluna para a seção marcada ficar à vista (a Parte 2 tem muitas seções)."""
        cv, inner = self.rail_cv, self.rail_inner
        try:
            cv.update_idletasks()
            total, ch = max(1, inner.winfo_height()), cv.winfo_height()
            if total <= ch:
                return
            y = w.winfo_rooty() - inner.winfo_rooty()
            top = cv.canvasy(0)
            if y < top or y + w.winfo_height() > top + ch:
                cv.yview_moveto(max(0.0, (y - ch / 3) / total))
        except tk.TclError:
            pass

    def show(self, i):
        if i == self.current:
            return
        if self.current is not None:
            self.pages[self.current][0].pack_forget()
        self.current = i
        for k, (fr, lb, stripe) in enumerate(self.tabs):
            fill, tint, on_fill, _ = TUT_COLORS[k % len(TUT_COLORS)]
            on = k == i
            fr.configure(bg=fill if on else tint)
            lb.configure(bg=fill if on else tint, fg=on_fill if on else TUT_INK)
        for k, secs in enumerate(self.rail_secs):
            if k == i:
                secs.pack(fill="x", pady=(2, 12))
            else:
                secs.pack_forget()
        p = self.data["tabs"][i]
        fill, tint, on_fill, _ = TUT_COLORS[i % len(TUT_COLORS)]
        chip_text = "TL;DR" if "TL;DR" in p["tab"] else re.sub(r"\s*·.*$", "", p["tab"])
        self.rail_chip.configure(text=chip_text, bg=fill, fg=on_fill, width=0 if len(chip_text) > 2 else 2)
        self.rail_name.configure(text=p["title"] if "TL;DR" in p["tab"] else re.sub(r"^\d+\s*·\s*", "", p["tab"]))
        if self.sections[i]:                        # aba sem seções (TL;DR): sem coluna
            self.rail_line.pack(side="left", fill="y", before=self.body)
            self.rail_holder.pack(side="left", fill="y", before=self.rail_line)
        else:
            self.rail_holder.pack_forget()
            self.rail_line.pack_forget()
        self.pages[i][0].pack(fill="both", expand=True)
        self.rail_cv.yview_moveto(0)
        self.pages[i][1].focus_set()
        self.after_idle(lambda: self._spy(i))

    def go(self, anchor):
        if not anchor or anchor not in self.data["anchors"]:
            return
        i = self.data["anchors"][anchor]
        self.show(i)
        t = self.pages[i][1]
        t.update_idletasks()
        if ("a_" + anchor) in t.mark_names():
            t.yview("a_" + anchor)
        else:
            t.yview_moveto(0)

    def zoom(self, img, title):
        """Print em tamanho real numa janela própria (Esc ou clique fecha)."""
        if self._zoom is not None and self._zoom.winfo_exists():
            self._zoom.destroy()
        z = tk.Toplevel(self)
        z.title(title or "Tutorial")
        z.configure(bg=TUT_BG)
        w, h = img.width(), img.height()
        sw, sh = self.winfo_screenwidth() - 60, self.winfo_screenheight() - 120
        cv = tk.Canvas(z, width=min(w, sw), height=min(h, sh), bg=TUT_BG, highlightthickness=0,
                       scrollregion=(0, 0, w, h), cursor="hand2")
        if w > sw:
            xs = ttk.Scrollbar(z, orient="horizontal", command=cv.xview)
            cv.configure(xscrollcommand=xs.set)
            xs.pack(side="bottom", fill="x")
        if h > sh:
            ys = ttk.Scrollbar(z, orient="vertical", command=cv.yview)
            cv.configure(yscrollcommand=ys.set)
            ys.pack(side="right", fill="y")
        cv.pack(fill="both", expand=True)
        cv.create_image(0, 0, image=img, anchor="nw")
        cv.bind("<Button-1>", lambda e: z.destroy())
        z.bind("<Escape>", lambda e: z.destroy())
        z.update_idletasks()
        z.geometry(f"+{max(0, (self.winfo_screenwidth() - z.winfo_reqwidth()) // 2)}+"
                   f"{max(0, (self.winfo_screenheight() - z.winfo_reqheight()) // 2 - 20)}")
        z.focus_set()
        self._zoom = z


HELP_TEXT = """ATALHOS (funcionam com o app aberto, mesmo em outra janela)

{rec}  começa a gravar
{save}  termina e SALVA a gravação (vai para a biblioteca e para o primeiro F livre)
{discard}  termina e DESCARTA a gravação
F1–F12  reproduz a macro encaixada nessa tecla
{stop}  interrompe a reprodução na hora (o Esc fica livre para as macros)

Para trocar esses atalhos: Opções > seção Atalhos.
{rec} e F1–F12 podem ser desligados na caixa "Atalhos globais ligados".
{save}, {discard} e {stop} só agem durante a gravação/reprodução.
"Som ao concluir" (acima da lista de passos): dois bipes quando a macro termina.

EDITOR
Duplo clique em "Espera (ms)", "X", "Y" ou "Detalhe" edita o valor direto (Enter confirma, Tab vai
para o próximo). No Detalhe de uma tecla, aperte a nova tecla; num movimento de câmera, digite Δx Δy.
Duplo clique em outra coluna ou Enter: editar o passo.  Delete: excluir.
Ctrl+Z desfaz, Ctrl+Y refaz.  Ctrl+A seleciona todos os passos.
↑/↓ do teclado: passo de cima/de baixo.  Home/End: primeiro/último.  Com Shift: seleciona até lá.
Botões ↑ ↓: mudam a ordem; segurando, continuam movendo.
Ctrl+C copia, Ctrl+X recorta e Ctrl+V cola os passos selecionados (também em outra macro).
Ctrl+M mescla movimentos do mouse seguidos num só (soma os deslocamentos e as esperas).
Tudo é salvo automaticamente na pasta "macros".

GRUPOS, SE, ENQUANTO, REPETIR, IR PARA
Ctrl+G (ou botão Agrupar) agrupa os passos selecionados; Ctrl+Shift+G desagrupa.
Ou: duplo clique na coluna "Grupo(s)" do primeiro passo e depois do último.
Setinha ao lado do nome abre/fecha o grupo. Duplo clique no nome: renomear.
A linha do grupo selecionada vale pelo grupo inteiro (copiar, mover, excluir).
Linha "fim": ↑/↓ muda onde o bloco termina; Delete desfaz o bloco e mantém os passos.
Inserir > Se / Enquanto / Repetir N vezes / Ir para o passo #.
Dentro de um Se, Inserir também oferece Senão: o que vem depois dele roda quando a condição é falsa.
Se e Enquanto usam "Comparar imagem": cor de pixels na tela. Com a janela aberta,
ponha o mouse no ponto e aperte {rec} para guardar posição e cor;
{save} salva e fecha, {discard} cancela (funcionam com o jogo na frente).
Se o mouse não serve no jogo: "Print em 3 s" tira um print da tela e você clica no ponto na imagem
(roda = zoom, arrastar com a roda apertada = mover, clique direito na marcação = tira o pixel).
{stop} interrompe também laços sem fim (Enquanto, Repetir 0 vezes, Ir para).

BIBLIOTECA
Arraste uma macro (ou várias selecionadas) para mudar a ordem.
Pastas: "Nova pasta"; arraste macros até o meio da linha da pasta para pôr dentro;
F2 renomeia; botão direito: mover para pasta, tirar da pasta, excluir pasta (as macros ficam).
Ctrl+clique / Shift+clique / Ctrl+A seleciona várias macros para Duplicar, Excluir ou Exportar de uma vez.

JOGOS 3D (câmera segue o mouse)
Campo "Mouse" da macro: Automático (padrão) reproduz a câmera como movimento relativo
nos trechos em que o cursor estava escondido. Se a câmera não mexer, use "Relativo (câmera 3D)".
Macros gravadas antes desta versão precisam ser gravadas de novo.

Guia completo e limitações: GUIA.txt, na pasta do programa."""


# ---------------------------------------------------------------------------
# Janela principal
# ---------------------------------------------------------------------------
class App:
    def __init__(self, root, selftest_dir=None):
        self.root = root
        try:     # ícone em todas as janelas (barra de título e de tarefas); sem o arquivo, fica o padrão
            root.iconbitmap(default=ICON_PATH)
        except tk.TclError:
            pass
        self.q = queue.Queue()
        self.cfg = load_config()
        set_language(self.cfg["lang"])
        self.lib = Library()
        load_errors = self.lib.load_all()
        self.lib.order = list(self.cfg["lib_order"])
        self.lib.folders = self.cfg["folders"]     # mesmo objeto: mudou aqui, vai para o config.json
        # arquivos com o nome da macro e pastas de verdade: na 1ª vez valem as pastas do programa; depois, o
        # que está no disco (mover um arquivo de pasta no Explorer move a macro no programa)
        self.lib.adopt_disk_layout(all_macros=bool(self.cfg.get("disk_layout")))
        try:
            self.lib.sync_files()
            if not self.cfg.get("disk_layout"):
                self.cfg["disk_layout"] = True
            self.cfg["lib_order"] = self.lib.order
            save_config(self.cfg)
        except OSError:
            log_exception("organizar os arquivos das macros")
        self.slots = {int(k): v for k, v in self.cfg["slots"].items() if v in self.lib.macros}
        self.hooks = InputHooks(self.q)
        self.hooks.hotkeys_enabled = self.cfg["hotkeys_enabled"]
        self.hooks.hotkeys = self.cfg["hotkeys"]
        self.hooks.rec_factory = lambda: Recording(self.cfg["clicks_only"], self.cfg["min_move_ms"])
        self.player = None
        self.playing_id = None
        self.play_warning = ""
        self.current_id = None
        self.undo = {}
        self.redo = {}
        self.timers = {}               # janelas dos cronômetros abertas ("timer", "timer_prog")
        self._move_burst = None       # agrupa no Desfazer os ↑/↓ seguidos (segurar o botão)
        self._hold_job = None
        self._lib_drag = None
        self.anchors = {}             # âncora do Shift (por lista), como no Explorador
        self.step_clip = []           # passos copiados (Ctrl+C / Ctrl+X)
        self._pick_target = None      # janela "Comparar imagem" aberta (recebe o pixel do atalho)
        self._group_pick = None       # 1º duplo clique na coluna Grupo(s): (macro, passo de início)
        self._goto_snap = None
        self.minimized_by_us = False
        self._loading = False
        self.last_msg = ""
        self.selftest_dir = selftest_dir

        root.report_callback_exception = self._report_exception
        self._build_ui()
        self._refresh_library()
        # abre com a 1ª macro visível (macro dentro de pasta fechada não abre a pasta)
        rows = [r for r in self._rows(self.lib_tree) if not is_folder(r)]
        if rows:
            self.select_macro(rows[0])
        else:
            self._load_editor(None)

        if not self.hooks.start():
            messagebox.showerror(APP_NAME, tr("Não consegui instalar a captura de teclado e mouse.\n\n{v0}", v0=self.hooks.error or 'tempo esgotado'))
        self._update_slot_hooks()
        root.protocol("WM_DELETE_WINDOW", self.on_close)
        root.after(15, self._poll)
        root.after(200, self._tick)
        self._set_idle_status()
        if load_errors:
            messagebox.showwarning(APP_NAME, tr("Algumas macros não foram abertas:\n\n") + "\n".join(load_errors[:10]))
        if selftest_dir:
            root.after(1000, self._selftest)
        else:
            root.after(1500, self._check_trash)

    # ----------------------------------------------------------------- UI
    def _build_ui(self):
        r = self.root
        r.title(APP_NAME)
        apply_theme(r, {"light": False, "dark": True}.get(self.cfg.get("theme", "auto")), self.cfg.get("colorblind", False))
        r.after(150, lambda: dark_titlebar(r))
        style = ttk.Style(r)
        base = tkfont.nametofont("TkDefaultFont")
        style.configure("Treeview", rowheight=int(base.metrics("linespace") * 1.45))
        self.bold_font = tkfont.Font(r, font=base)
        self.bold_font.configure(weight="bold")
        scale =r.winfo_fpixels("1i") / 96.0
        wa = wintypes.RECT()  # área útil da tela (sem a barra de tarefas)
        if not user32.SystemParametersInfoW(0x0030, 0, ctypes.byref(wa), 0):
            wa.left, wa.top, wa.right, wa.bottom = 0, 0, r.winfo_screenwidth(), r.winfo_screenheight() - 40
        wa_w, wa_h = wa.right - wa.left, wa.bottom - wa.top
        title_h = int(32 * scale)  # barra de título e bordas
        w = min(int(1240 * scale), wa_w - 16)
        h = min(int(780 * scale), wa_h - title_h - 8)
        r.minsize(min(int(980 * scale), w), min(int(560 * scale), h))
        geo = self.cfg.get("geometry", "")
        if re.fullmatch(r"\d+x\d+\+-?\d+\+-?\d+", geo or "") and geometry_on_screen(geo):
            r.geometry(geo)
        else:
            x = wa.left + (wa_w - w) // 2
            y = wa.top + max(0, (wa_h - h - title_h) // 2)
            r.geometry(f"{w}x{h}+{x}+{y}")

        # barra de botões
        bar = ttk.Frame(r, padding=(8, 8, 8, 4))
        bar.pack(fill="x")
        self.b_rec = ttk.Button(bar, text=tr("●  Gravar"), command=lambda: self.start_recording(True),
                                style="Primary.TButton")
        self.b_save = ttk.Button(bar, text=tr("✔  Salvar gravação"), command=self.ui_save_recording)
        self.b_discard = ttk.Button(bar, text=tr("✖  Descartar"), command=self.ui_discard_recording)
        self.b_play = ttk.Button(bar, text=self._plain(tr("▶  Reproduzir selecionada")), command=self.ui_play)
        self.b_stop = ttk.Button(bar, text=tr("■  Parar"), command=self.ui_stop)
        for wdg in (self.b_rec, self.b_save, self.b_discard):
            wdg.pack(side="left", padx=(0, 4), ipady=3)
        ttk.Separator(bar, orient="vertical").pack(side="left", fill="y", padx=8)
        for wdg in (self.b_play, self.b_stop):
            wdg.pack(side="left", padx=(0, 4), ipady=3)
        ttk.Button(bar, text=tr("Tutorial"), command=self.show_tutorial).pack(side="right")
        ttk.Button(bar, text=tr("Opções"), command=self.show_options).pack(side="right", padx=4)
        self.hotkeys_var = tk.BooleanVar(value=self.cfg["hotkeys_enabled"])
        ttk.Checkbutton(bar, text=tr("Atalhos globais ligados"), variable=self.hotkeys_var,
                        command=self._toggle_hotkeys).pack(side="right", padx=10)

        # status
        self.status_font = tkfont.Font(r, family=_font_family(r, "Bahnschrift SemiBold", "Segoe UI Semibold"), size=11)
        self.status = tk.Label(r, anchor="w", padx=12, pady=7, font=self.status_font)
        self.status.pack(fill="x", padx=8)

        pw = ttk.PanedWindow(r, orient="horizontal")
        pw.pack(fill="both", expand=True, padx=8, pady=(6, 8))
        left = ttk.Frame(pw)
        right = ttk.Frame(pw)
        pw.add(left, weight=0)
        pw.add(right, weight=1)

        # atalhos F1–F12 (embaixo, em duas colunas: F1–F6 e F7–F12) — empacotado antes para não sumir
        lf_outer, lf = band_panel(left, tr(" Atalhos F1–F12 "))
        lf_outer.pack(side="bottom", fill="x", pady=(8, 0))
        stf = ttk.Frame(lf)
        stf.pack(fill="x")
        self.slots_trees = []
        ks = 2 if scale < 1.4 else 3
        self.key_imgs = {n: key_block_image(r, f"F{n}", ks, 17 * ks, 9 * ks) for n in range(1, 13)}
        style.configure("Slots.Treeview", rowheight=max(int(base.metrics("linespace") * 1.45), 9 * ks + 4))
        for col in range(2):
            st = ttk.Treeview(stf, columns=("k", "m"), displaycolumns=("m",), show="tree headings", height=6,
                              selectmode="browse", style="Slots.Treeview")
            st.heading("#0", text=tr("Tecla"))
            st.heading("m", text=tr("Macro"), anchor="w")
            st.column("#0", width=17 * ks + 24, anchor="center", stretch=False)
            st.column("m", width=int(125 * scale))
            st.tag_configure("empty", foreground=PAL["empty"])
            st.grid(row=0, column=col, sticky="we", padx=(0, 6) if col == 0 else 0)
            stf.columnconfigure(col, weight=1)
            for n in range(1 + 6 * col, 7 + 6 * col):
                st.insert("", "end", iid=f"slot{n}", values=(f"F{n}", ""), image=self.key_imgs[n])
            st.bind("<<TreeviewSelect>>", lambda e, t=st: self._on_slot_select(t))
            self.slots_trees.append(st)
        self.slots_tree = self.slots_trees[0]
        ttk.Button(stf, text=tr("Tirar a macro desta tecla"), command=self.clear_selected_slot).grid(
            row=1, column=0, pady=(6, 0))
        ttk.Button(stf, text=tr("Tirar todas as macros"), command=self.clear_all_slots).grid(
            row=1, column=1, pady=(6, 0))

        # biblioteca (em cima, ocupa o resto da altura)
        lb_outer, lb = band_panel(left, tr(" Biblioteca de macros "))
        lb_outer.pack(fill="both", expand=True)
        self.lib_frame = lb_outer
        bb = ttk.Frame(lb)
        bb.pack(side="bottom", fill="x", pady=(6, 0))
        for i, (text, cmd) in enumerate(((tr("Nova"), self.new_empty_macro), (tr("Nova pasta"), self.new_folder),
                                         (tr("Duplicar"), self.duplicate_macro), (tr("Excluir"), self.delete_macro),
                                         (tr("Importar"), self.import_macros), (tr("Exportar"), self.export_macro))):
            ttk.Button(bb, text=text, command=cmd).grid(row=i // 3, column=i % 3, sticky="we",
                                                        padx=(0, 4), pady=(0, 3))
            bb.columnconfigure(i % 3, weight=1, uniform="libbtn")
        tf = ttk.Frame(lb)
        tf.pack(fill="both", expand=True)
        self.lib_tree = ttk.Treeview(tf, columns=("slot", "steps", "dur"), displaycolumns=("steps", "dur"),
                                     show="tree headings", selectmode="extended", height=6)
        kw, kh = self.key_imgs[1].width(), self.key_imgs[1].height()
        self.no_key_img = tk.PhotoImage(master=r, width=kw, height=kh)   # vazio: alinha os nomes sem tecla
        self.lib_tree.heading("#0", text=tr("Nome"), anchor="w")
        self.lib_tree.column("#0", width=int(170 * scale), stretch=True)
        for c, t, wd, anc in (("slot", tr("Atalho"), 62, "center"), ("steps", tr("Passos"), 55, "e"),
                              ("dur", tr("Duração"), 70, "e")):
            self.lib_tree.heading(c, text=t)
            self.lib_tree.column(c, width=int(wd * scale), anchor=anc, stretch=False)
        self.folder_icon = self._make_folder_icon()
        self.lib_tree.tag_configure("folder", font=self.bold_font)
        self.lib_tree.tag_configure("drop", background=PAL["drop"])
        ys = ttk.Scrollbar(tf, orient="vertical", command=self.lib_tree.yview)
        self.lib_tree.configure(yscrollcommand=ys.set)
        self.lib_tree.pack(side="left", fill="both", expand=True)
        ys.pack(side="right", fill="y")
        self.lib_tree.bind("<<TreeviewSelect>>", self._on_lib_select)
        self.lib_tree.bind("<<TreeviewOpen>>", lambda e: self._on_folder_toggle(True))
        self.lib_tree.bind("<<TreeviewClose>>", lambda e: self._on_folder_toggle(False))
        self.lib_tree.bind("<Delete>", lambda e: self.delete_macro())
        self.lib_tree.bind("<F2>", lambda e: self.rename_folder())
        self.lib_tree.bind("<Button-3>", self._lib_menu)
        self._bind_list_keys(self.lib_tree)
        # arrastar para mudar a ordem ou pôr numa pasta
        self.lib_tree.bind("<Button-1>", self._lib_press)
        self.lib_tree.bind("<B1-Motion>", self._lib_motion)
        self.lib_tree.bind("<ButtonRelease-1>", self._lib_release)
        self.drop_line = tk.Frame(self.lib_tree, height=2, background=PAL["primary"])

        # editor
        ed_outer, ed = band_panel(right, tr(" Editor da macro selecionada "))
        ed_outer.pack(fill="both", expand=True)
        self.editor_frame = ed_outer
        r1 = ttk.Frame(ed)
        r1.pack(fill="x")
        self.name_var = tk.StringVar()
        self.slot_var = tk.StringVar()
        self.repeat_var = tk.StringVar()
        self.rwait_var = tk.StringVar()
        self.swait_var = tk.StringVar()
        ttk.Label(r1, text=tr("Nome:")).pack(side="left")
        self.name_entry = ttk.Entry(r1, textvariable=self.name_var, width=32)
        self.name_entry.pack(side="left", padx=(4, 16))
        ttk.Label(r1, text=tr("Atalho:")).pack(side="left")
        self.slot_combo = ttk.Combobox(r1, textvariable=self.slot_var, state="readonly", width=7,
                                       values=["—"] + [f"F{n}" for n in range(1, 13)])
        self.slot_combo.pack(side="left", padx=4)
        self.slot_combo.bind("<<ComboboxSelected>>", self._on_slot_combo)
        ttk.Label(r1, text=tr("Mouse:")).pack(side="left", padx=(16, 0))
        self.mmode_var = tk.StringVar()
        self.mmode_combo = ttk.Combobox(r1, textvariable=self.mmode_var, state="readonly", width=19,
                                        values=[MOUSE_MODE_LABELS[k] for k in MOUSE_MODES])
        self.mmode_combo.pack(side="left", padx=4)
        self.mmode_combo.bind("<<ComboboxSelected>>", lambda e: self._commit_fields())
        self.name_entry.bind("<Return>", lambda e: self._commit_fields())
        self.name_entry.bind("<FocusOut>", lambda e: self._commit_fields())

        r2 = ttk.Frame(ed)
        r2.pack(fill="x", pady=(8, 0))
        spins = []
        ttk.Label(r2, text=tr("Executar")).pack(side="left")
        spins.append(ttk.Spinbox(r2, textvariable=self.repeat_var, from_=0, to=999999, width=7))
        spins[-1].pack(side="left", padx=4)
        ttk.Label(r2, text=tr("vez(es)  (0 = sem parar)")).pack(side="left", padx=(0, 18))
        ttk.Label(r2, text=tr("Espera antes de repetir:")).pack(side="left")
        spins.append(ttk.Spinbox(r2, textvariable=self.rwait_var, from_=0, to=100000000, increment=100, width=9))
        spins[-1].pack(side="left", padx=4)
        ttk.Label(r2, text=tr("ms")).pack(side="left", padx=(0, 18))
        ttk.Label(r2, text=tr("Espera inicial:")).pack(side="left")
        spins.append(ttk.Spinbox(r2, textvariable=self.swait_var, from_=0, to=100000000, increment=500, width=9))
        spins[-1].pack(side="left", padx=4)
        ttk.Label(r2, text=tr("ms")).pack(side="left")
        for s in spins:
            s.configure(command=self._commit_fields)
            s.bind("<Return>", lambda e: self._commit_fields())
            s.bind("<FocusOut>", lambda e: self._commit_fields())

        self.info_var = tk.StringVar()
        ri = ttk.Frame(ed)
        ri.pack(fill="x", pady=(8, 4))
        self.show_moves = tk.BooleanVar(value=self.cfg["show_moves"])
        ttk.Checkbutton(ri, text=tr("Mostrar movimentos do mouse"), variable=self.show_moves,
                        command=self._toggle_moves).pack(side="right")
        self.done_sound_var = tk.BooleanVar(value=False)
        self.done_sound_cb = ttk.Checkbutton(ri, text=tr("Som ao concluir"), variable=self.done_sound_var,
                                             command=self._toggle_done_sound)
        self.done_sound_cb.pack(side="right", padx=(0, 16))
        ttk.Button(ri, text=tr("Variáveis"), command=self.show_vars).pack(side="right", padx=(0, 16))
        ttk.Label(ri, textvariable=self.info_var, foreground=PAL["muted"]).pack(side="left", fill="x")

        # Ctrl+F: barra "Achar passo" (aparece só quando usada)
        fb = self.find_bar = ttk.Frame(ed)
        ttk.Label(fb, text=tr("Achar passo:")).pack(side="left")
        self.find_var = tk.StringVar()
        self.find_entry = ttk.Entry(fb, textvariable=self.find_var, width=30)
        self.find_entry.pack(side="left", padx=4)
        ttk.Button(fb, text="↑", width=3, command=lambda: self._find_step(-1)).pack(side="left")
        ttk.Button(fb, text="↓", width=3, command=lambda: self._find_step(1)).pack(side="left", padx=(2, 0))
        self.find_info = tk.StringVar()
        ttk.Label(fb, textvariable=self.find_info, foreground=PAL["muted"]).pack(side="left", padx=8)
        ttk.Button(fb, text=tr("Fechar"), command=self._find_close).pack(side="right")
        self.find_var.trace_add("write", lambda *a: self._find_step(0))
        fe = self.find_entry
        for seq, d in (("<Return>", 1), ("<KP_Enter>", 1), ("<Down>", 1), ("<Shift-Return>", -1), ("<Up>", -1)):
            fe.bind(seq, lambda e, d=d: (self._find_step(d), "break")[1])
        fe.bind("<Escape>", lambda e: (self._find_close(), "break")[1])

        tf2 = ttk.Frame(ed)
        tf2.pack(fill="both", expand=True)
        self._steps_frame = tf2
        cols = (("n", "#", 45, "e"), ("t", tr("Momento (s)"), 92, "e"), ("wait", tr("Espera (ms)"), 88, "e"),
                ("act", tr("Ação"), 165, "w"), ("x", "X", 50, "e"), ("y", "Y", 50, "e"),
                ("det", tr("Detalhe"), 180, "w"))
        # coluna da árvore (#0) = "Grupo(s)": nome do grupo com a setinha de abrir/fechar
        self.steps_tree = ttk.Treeview(tf2, columns=[c[0] for c in cols], show="tree headings",
                                       selectmode="extended")
        self.steps_tree.heading("#0", text=tr("Grupo(s)"))
        self.steps_tree.column("#0", width=int(110 * scale), stretch=False)
        for c, t, wd, anc in cols:
            self.steps_tree.heading(c, text=t)
            self.steps_tree.column(c, width=int(wd * scale), anchor=anc, stretch=(c == "det"))
        ys2 = ttk.Scrollbar(tf2, orient="vertical", command=self.steps_tree.yview)
        self.steps_tree.configure(yscrollcommand=ys2.set)
        self.steps_tree.pack(side="left", fill="both", expand=True)
        ys2.pack(side="right", fill="y")
        st = self.steps_tree
        st.tag_configure("move", foreground=PAL["move_ink"])
        st.tag_configure("mouse", background=PAL["row_mouse"])
        st.tag_configure("wheel", background=PAL["row_wheel"])
        st.tag_configure("key", background=PAL["row_key"])
        st.tag_configure("wait", background=PAL["row_wait"])
        st.tag_configure("block", background=PAL["row_block"])
        st.tag_configure("else", background=PAL["row_else"], foreground=PAL["else_ink"])
        st.tag_configure("end", foreground=PAL["end_ink"], background=PAL["row_end"])
        st.tag_configure("goto", background=PAL["row_goto"])
        st.tag_configure("var", background=PAL["row_var"])
        st.tag_configure("endink", foreground=PAL["end_ink"])
        self._grp_tags = set()
        st.bind("<Double-1>", self._on_steps_double)
        st.bind("<Button-3>", self._steps_right_click)     # botão direito = Inserir depois desse passo
        st.bind("<<TreeviewOpen>>", lambda e: self._on_group_toggle(True))
        st.bind("<<TreeviewClose>>", lambda e: self._on_group_toggle(False))
        for k in ("g", "G"):
            st.bind(f"<Control-{k}>", lambda e: (self.group_steps(), "break")[1])
            st.bind(f"<Control-Shift-{k}>", lambda e: (self.ungroup_steps(), "break")[1])
        st.bind("<Escape>", lambda e: self._cancel_group_pick())
        st.bind("<Return>", lambda e: self.edit_step())
        st.bind("<Delete>", lambda e: self.delete_steps())
        for key, fn in (("c", self.copy_steps), ("x", self.cut_steps), ("v", self.paste_steps),
                        ("m", self.merge_moves)):
            for k in (key, key.upper()):
                st.bind(f"<Control-{k}>", lambda e, f=fn: (f(), "break")[1])
        st.bind("<<TreeviewSelect>>", lambda e: self._update_info())
        self._bind_list_keys(st)
        st.bind("<Button-1>", lambda e: self._tv_click(st, e))

        r3 = ttk.Frame(ed)
        r3.pack(fill="x", pady=(8, 0))
        for text, cmd in ((tr("Inserir"), self.insert_step), (tr("Editar"), self.edit_step),
                          (tr("Duplicar"), self.duplicate_steps), (tr("Excluir"), self.delete_steps),
                          ("↑", -1), ("↓", 1), (tr("Mesclar"), self.merge_moves),
                          (tr("Agrupar"), self.group_steps), (tr("Desagrupar"), self.ungroup_steps),
                          (tr("Esperas"), self.adjust_waits),
                          (tr("Desfazer"), self.undo_last), (tr("Refazer"), self.redo_last)):
            wd = -6 if len(text) > 2 else 3     # largura do texto (mín. 6): em português a fileira toda precisa caber
            if isinstance(cmd, int):  # ↑ ↓: segurar o botão repete
                b = ttk.Button(r3, text=text, width=wd)
                b.bind("<ButtonPress-1>", lambda e, d=cmd: self._hold_start(d))
                b.bind("<ButtonRelease-1>", lambda e: self._hold_stop())
                b.bind("<Leave>", lambda e: self._hold_stop())
                b.bind("<space>", lambda e, d=cmd: self.move_steps(d))
            else:
                b = ttk.Button(r3, text=text, command=cmd, width=wd)
            b.pack(side="left", padx=(0, 4))
        self.hint_label = ttk.Label(ed, foreground=PAL["muted"], text=(
            tr("Dica: duplo clique em \"Espera\", \"X\", \"Y\" ou \"Detalhe\" muda o valor direto. "
            "Duplo clique em \"Grupo(s)\" marca o início e depois o fim de um grupo (Ctrl+G agrupa a seleção). "
            "Se/Enquanto/Repetir/Ir para: Inserir. Ctrl+F acha um passo.")))
        self.hint_label.pack(fill="x", pady=(6, 0))
        self.hint_label.bind("<Configure>", lambda e: self.hint_label.configure(wraplength=max(200, e.width - 12)))

        r.bind_all("<Control-z>", self._on_ctrl_z)
        r.bind_all("<Control-Z>", self._on_ctrl_z)
        for seq in ("<Control-f>", "<Control-F>"):
            r.bind_all(seq, self._on_ctrl_f)
        r.bind_all("<F3>", lambda e: self._find_key(e, 1))
        r.bind_all("<Shift-F3>", lambda e: self._find_key(e, -1))
        r.bind_all("<Control-y>", self._on_ctrl_y)
        r.bind_all("<Control-Y>", self._on_ctrl_y)
        r.bind("<KeyPress>", self._on_root_key, add="+")
        self._update_hotkey_texts()

    # ------------------------------------------------------------ Ctrl+F: achar um passo
    def _on_ctrl_f(self, ev):
        """Abre a barra "Achar passo" em cima da lista de passos (só na janela principal)."""
        try:
            if ev.widget.winfo_toplevel() is not self.root:
                return None
        except (tk.TclError, AttributeError):
            return None
        if not self._cur():
            return "break"
        if not self.find_bar.winfo_ismapped():
            self.find_bar.pack(fill="x", pady=(0, 6), before=self._steps_frame)
        self.find_entry.focus_set()
        self.find_entry.select_range(0, "end")
        self._find_step(0)
        return "break"

    def _find_key(self, ev, d):
        if self.find_bar.winfo_ismapped() and ev.widget.winfo_toplevel() is self.root:
            self._find_step(d)
            return "break"
        return None

    def _find_close(self):
        self.find_bar.pack_forget()
        self.find_info.set("")
        self.steps_tree.focus_set()

    def _find_step(self, direction):
        """Seleciona o passo que tem o texto (em qualquer coluna; sem maiúsculas e acentos). direction: 0 = o
        primeiro a partir do selecionado, 1 = próximo, -1 = anterior (dá a volta). Abre o grupo se precisar."""
        t = self.steps_tree
        q = fold_text(self.find_var.get())
        if not q:
            self.find_info.set("")
            return
        order = []

        def walk(p):
            for k in t.get_children(p):
                order.append(k)
                walk(k)
        walk("")
        hits = [k for k in order if q in fold_text(" ".join([str(t.item(k, "text"))]
                                                            + [str(v) for v in t.item(k, "values")]))]
        if not hits:
            self.find_info.set(tr("nada encontrado"))
            return
        pos = {k: i for i, k in enumerate(order)}
        cur = t.focus() or (t.selection()[0] if t.selection() else "")
        c = pos.get(cur, -1)
        if direction == 0:
            k = next((h for h in hits if pos[h] >= c), hits[0])
        elif direction > 0:
            k = next((h for h in hits if pos[h] > c), hits[0])
        else:
            k = next((h for h in reversed(hits) if pos[h] < c), hits[-1])
        t.see(k)
        t.selection_set(k)
        t.focus(k)
        self.find_info.set(tr("{i} de {n}", i=hits.index(k) + 1, n=len(hits)))
        self._update_info()

    # ------------------------------------------------------------ lembrete da trash
    def _check_trash(self, force=False):
        """Lembra de esvaziar macros\\trash quando ela tem muitas macros ou macros velhas."""
        if not force and (self.selftest_dir or not self.cfg.get("trash_remind", True) or self.hooks.mode != "idle"):
            return
        items = trash_items()
        if not items:
            return
        age = (time.time() - min(m for _, m in items)) / 86400
        if not force:
            if len(items) < TRASH_REMIND_COUNT and age < TRASH_REMIND_DAYS:
                return
            if time.time() - float(self.cfg.get("trash_reminded", 0.0)) < TRASH_SNOOZE_DAYS * 86400:
                return
        self.cfg["trash_reminded"] = time.time()
        save_config(self.cfg)
        TrashDialog(self, len(items), int(age)).show()

    # ------------------------------------------------------------ atalhos
    def hk_name(self, action):
        return hotkey_name(self.cfg["hotkeys"][action])

    @staticmethod
    def _plain(text):
        """Tira o símbolo do começo do rótulo (✔ ✖ ▶ ▸ ■): só o ● do Gravar fica (revisão do visual)."""
        return text.lstrip("✔✖▶▸■ ").strip()

    def _update_hotkey_texts(self):
        self.b_rec.configure(text=tr("●  Gravar  ({v0})", v0=self.hk_name('record')))
        self.b_save.configure(text=self._plain(tr("✔  Salvar gravação  ({v0})", v0=self.hk_name('save'))))
        self.b_discard.configure(text=self._plain(tr("✖  Descartar  ({v0})", v0=self.hk_name('discard'))))
        self.b_stop.configure(text=self._plain(tr("■  Parar  ({v0})", v0=self.hk_name('stop'))))

    def _on_root_key(self, ev):
        """Atalho de gravar com a janela do app em foco (fora de campos de texto)."""
        if self.hooks.mode != "idle":
            return None
        w = self.root.focus_get()
        if isinstance(w, (tk.Entry, ttk.Entry, ttk.Spinbox, ttk.Combobox, tk.Text)):
            return None
        vk = TK_KP_VK.get(ev.keysym, ev.keycode)
        if hotkey_matches(self.cfg["hotkeys"]["record"], vk, False, InputHooks._mods()):
            self.start_recording(False)
            return "break"
        return None

    # ------------------------------------------------------------ helpers
    def _report_exception(self, exc, val, tb):
        log_exception("interface")
        messagebox.showerror(APP_NAME, tr("Ocorreu um erro: {val}\n\nDetalhes em txt\\errors.log.", val=val))

    def _cur(self):
        return self.lib.macros.get(self.current_id) if self.current_id else None

    def _slot_of(self, mid):
        for n, v in self.slots.items():
            if v == mid:
                return n
        return None

    def _save_slots(self):
        self.cfg["slots"] = {str(k): v for k, v in sorted(self.slots.items())}
        save_config(self.cfg)
        self._update_slot_hooks()

    def _update_slot_hooks(self):
        self.hooks.slots_assigned = {VK_F1 + n - 1 for n, mid in self.slots.items() if mid in self.lib.macros}

    def _save_current(self):
        if self.current_id:
            self._fix_goto_targets()
            try:
                self.lib.save(self.current_id)
            except Exception as e:
                log_exception("salvar macro")
                messagebox.showerror(APP_NAME, tr("Não consegui salvar a macro: {e}", e=e))

    def _push_undo(self):
        m = self._cur()
        if m is None:
            return
        stack = self.undo.setdefault(self.current_id, [])
        stack.append(copy.deepcopy(m))
        if len(stack) > 50:
            del stack[0]
        self.redo.pop(self.current_id, None)   # mudança nova: não dá mais para refazer
        self._move_burst = None
        # foto da lista antes da mudança: serve para o "Ir para" acompanhar o passo de destino
        self._goto_snap = (self.current_id, list(m["steps"]))

    def _fix_goto_targets(self):
        """Depois de inserir/apagar/mover passos, cada "Ir para #n" passa a apontar para o mesmo
        passo de antes (pelo objeto), no número novo. Se o destino foi apagado, o número fica."""
        snap = getattr(self, "_goto_snap", None)
        m = self._cur()
        if not snap or snap[0] != self.current_id or not m:
            return
        old = snap[1]
        steps = m["steps"]
        if not any(s["type"] == "goto" for s in steps):
            return
        pos = {id(s): i for i, s in enumerate(steps)}
        for s in steps:
            if s["type"] == "goto" and 1 <= s["target"] <= len(old):
                new = pos.get(id(old[s["target"] - 1]))
                if new is not None:
                    s["target"] = new + 1

    def _sel_indices(self, expand=True):
        """Passos selecionados. Início de bloco selecionado = o bloco inteiro (até o "fim")."""
        sel = {int(i) for i in self.steps_tree.selection()}
        m = self._cur()
        if expand and m and sel:
            pairs, _ = block_pairs(m["steps"])
            for i in list(sel):
                if i < len(m["steps"]) and m["steps"][i]["type"] in BLOCK_TYPES and i in pairs:
                    sel.update(range(i, pairs[i] + 1))
        return sorted(sel)

    # -------------------------------------------------------------- status
    def _set_status(self, text, kind="idle"):
        colors = {"idle": (PAL["primary"], PAL["on_primary"]), "rec": (PAL["rec"], PAL.get("on_rec", "#FFFFFF")),
                  "play": (PAL["play"], "#FFFFFF"), "warn": (PAL["warn"], "#FFFFFF")}
        bg, fg = colors[kind]
        self.status.configure(text=text, bg=bg, fg=fg)
        prefix = {"rec": tr("● GRAVANDO — "), "play": tr("▶ REPRODUZINDO — ")}.get(kind, "")
        self.root.title(prefix + APP_NAME)

    def _set_idle_status(self, msg=None):
        if msg is not None:
            self.last_msg = msg
        rk = self.hk_name("record")
        if self.hotkeys_var.get():
            hint = tr("{rk} grava · F1–F12 reproduz · {stop} interrompe", rk=rk, stop=self.hk_name("stop"))
        else:
            hint = tr("Atalhos globais DESLIGADOS: {rk} e F1–F12 não funcionam fora do app", rk=rk)
        text = tr("PRONTO") + "   ·   " + (self.last_msg + "     " if self.last_msg else "") + hint
        self._set_status(text, "warn" if not self.hotkeys_var.get() else "idle")
        self._update_buttons()

    def _update_buttons(self):
        mode = self.hooks.mode
        for b, on in ((self.b_rec, mode == "idle"), (self.b_save, mode == "recording"),
                      (self.b_discard, mode == "recording"), (self.b_play, mode == "idle"),
                      (self.b_stop, mode == "playing")):
            b.state(["!disabled"] if on else ["disabled"])

    def _tick(self):
        try:
            if self.hooks.mode == "recording":
                rec = self.hooks.rec
                if rec is not None:
                    secs = time.perf_counter() - rec.t0
                    self._set_status(tr("● GRAVANDO — {v0} eventos · {v1}      {v2} salva  ·  {v3} descarta", v0=len(rec.events), v1=fmt_dur(int(secs * 1000)), v2=self.hk_name('save'), v3=self.hk_name('discard')),
                                     "rec")
        finally:
            self.root.after(200, self._tick)

    def _poll(self):
        try:
            while True:
                msg = self.q.get_nowait()
                try:
                    self._handle(msg)
                except Exception:
                    log_exception(f"mensagem {msg[0]}")
        except queue.Empty:
            pass
        finally:
            self.root.after(15, self._poll)

    def _handle(self, msg):
        kind = msg[0]
        if kind == "rec_started":
            self._on_rec_started()
        elif kind == "rec_save":
            self._save_recording(msg[1], strip_last_click=False)
        elif kind == "rec_discard":
            self._discard_recording()
        elif kind == "play_slot":
            mid = self.slots.get(msg[1])
            if mid in self.lib.macros:
                self.play(mid, from_button=False)
        elif kind == "play_progress":
            n, total = msg[1], msg[2]
            m = self.lib.macros.get(self.playing_id, {"name": "?"})
            vezes = tr("execução {n} de {total}", n=n, total=total) if total else tr("execução {n} (sem parar)", n=n)
            self._set_status(tr("▶ REPRODUZINDO — \"{name}\" — {vezes}      {stop} interrompe", name=m["name"], vezes=vezes, stop=self.hk_name("stop"))
                             + (f"      {self.play_warning}" if self.play_warning else ""), "play")
        elif kind == "play_error":
            messagebox.showerror(APP_NAME, tr("Erro na reprodução: {v0}", v0=msg[1]))
        elif kind in ("pick_pixel", "pick_save", "pick_cancel"):
            d = self._pick_target
            if d is not None and d.winfo_exists():
                if kind == "pick_pixel":
                    d.add_from_cursor()
                elif kind == "pick_save":
                    d.ok()
                    if not d.winfo_exists():   # fechou (tolerância inválida mantém aberta com aviso)
                        beep("save", self.cfg["beep"])
                else:
                    d.cancel()
                    beep("discard", self.cfg["beep"])
        elif kind == "play_done":
            self._on_play_done(msg[1], msg[2])
        elif kind == "timer":
            self.timer_hotkey(msg[1])
        elif kind == "vars":
            self.live_vars = msg[1]
            w = getattr(self, "vars_win", None)
            if w is not None and w.winfo_exists():
                w.refresh()

    # ------------------------------------------------------------ gravação
    def start_recording(self, from_button):
        if self.hooks.mode != "idle":
            return
        self._commit_fields()
        if from_button and self.cfg["minimize_on_button"]:
            self.root.iconify()
            self.minimized_by_us = True
        rec = Recording(self.cfg["clicks_only"], self.cfg["min_move_ms"])
        if self.hooks.try_begin_recording(rec):
            self._on_rec_started()
        else:
            self._restore_window()

    def _on_rec_started(self):
        beep("start", self.cfg["beep"])
        self._set_status(tr("● GRAVANDO — {v0} salva  ·  {v1} descarta", v0=self.hk_name('save'), v1=self.hk_name('discard')), "rec")
        self._update_buttons()

    def ui_save_recording(self):
        rec = self.hooks.end_recording()
        if rec is not None:
            self._save_recording(rec, strip_last_click=True)

    def ui_discard_recording(self):
        if self.hooks.end_recording() is not None:
            self._discard_recording()

    def _save_recording(self, rec, strip_last_click):
        steps = rec.finish(strip_last_click)
        self._restore_window()
        if not any(s["type"] != "move" for s in steps) and len(steps) <= 1:
            beep("discard", self.cfg["beep"])
            self._set_idle_status(tr("Gravação vazia: nada foi salvo."))
            return
        m = new_macro(self.lib.next_name(), steps, screen_info())
        mid = self.lib.add(m)
        free = next((n for n in range(1, 13) if n not in self.slots), None)
        if free:
            self.slots[free] = mid
            self._save_slots()
        self._refresh_library()
        self.select_macro(mid)
        beep("save", self.cfg["beep"])
        where = tr(" na tecla F{free}", free=free) if free else tr(" (todas as teclas F1–F12 já estão ocupadas)")
        self._set_idle_status(tr("Salva como \"{v0}\"{where}: {v2} passos, {v3}.", v0=m['name'], where=where, v2=len(steps), v3=fmt_dur(macro_duration_ms(m))))

    def _discard_recording(self):
        self._restore_window()
        beep("discard", self.cfg["beep"])
        self._set_idle_status(tr("Gravação descartada."))

    def _restore_window(self):
        if self.minimized_by_us:
            self.minimized_by_us = False
            self.root.deiconify()

    # ---------------------------------------------------------- reprodução
    def ui_play(self):
        if not self.current_id:
            messagebox.showinfo(APP_NAME, tr("Selecione uma macro na biblioteca."))
            return
        self.play(self.current_id, from_button=True)

    def ui_stop(self):
        if self.player:
            self.player.stop_event.set()

    def play(self, mid, from_button):
        if self.hooks.mode != "idle":
            return
        self._commit_fields()
        m = self.lib.macros.get(mid)
        if not m or not m["steps"]:
            self._set_idle_status(tr("Essa macro não tem passos."))
            return
        extra = 0
        if from_button and self.cfg["minimize_on_button"]:
            self.root.iconify()
            self.minimized_by_us = True
            extra = 400  # tempo para a janela sair da frente
        p = Player(m, self.q, extra_start_ms=extra)
        if not self.hooks.try_begin_playing(p.stop_event):
            self._restore_window()
            return
        self.player, self.playing_id = p, mid
        self.play_warning = ""
        rec_scr, now = m.get("screen"), screen_info()
        if rec_scr and any(rec_scr.get(k) != now.get(k) for k in ("x", "y", "w", "h", "dpi") if k in rec_scr):
            self.play_warning = (tr("Atenção: tela diferente da gravação ({v0}×{v1} → {v2}×{v3}); os cliques podem errar o lugar.", v0=rec_scr.get('w'), v1=rec_scr.get('h'), v2=now['w'], v3=now['h']))
        self._set_status(tr("▶ REPRODUZINDO — \"{v0}\"      {v1} interrompe", v0=m['name'], v1=self.hk_name('stop')), "play")
        self._update_buttons()
        p.start()

    def _on_play_done(self, stopped, runs):
        self.hooks.end_playing()
        played = self.lib.macros.get(self.playing_id, {})
        name = played.get("name", "?")
        if stopped:
            beep("stop", self.cfg["beep"])  # buzzer duplo: interrompida (também dentro de loop)
        elif played.get("done_sound"):
            beep("done")  # dois bipes: terminou sozinha
        self.player = None
        self.playing_id = None
        self._restore_window()
        if stopped:
            self._set_idle_status(tr("Reprodução de \"{name}\" interrompida (execuções completas: {runs}).", name=name, runs=runs))
        else:
            self._set_idle_status(tr("Reprodução de \"{name}\" concluída ({runs}×).", name=name, runs=runs))

    # -------------------------------------------------------- biblioteca
    def _refresh_library(self):
        try:            # renomeou a macro ou a pasta, mudou de pasta: o arquivo vai junto
            self.lib.sync_files()
        except OSError:
            log_exception("organizar os arquivos das macros")
        sel = self.current_id
        t = self.lib_tree
        multi = [i for i in t.selection() if i != sel]
        foc = t.focus()
        t.delete(*t.get_children())
        for e, kids in self.lib.layout():
            parent = ""
            if kids is not None:
                f = self.lib.folders[e]
                t.insert("", "end", iid=e, text=f" {f['name']}  ({len(kids)})", image=self.folder_icon,
                         open=f["open"], values=("", "", ""), tags=("folder",))
                parent = e
            for mid in ([e] if kids is None else kids):
                m = self.lib.macros[mid]
                n = self._slot_of(mid)
                t.insert(parent, "end", iid=mid, text="  " + m["name"], image=self.key_imgs[n] if n else self.no_key_img,
                         values=(f"F{n}" if n else "", len(m["steps"]), fmt_dur(macro_duration_ms(m))))
        for n in range(1, 13):
            mid = self.slots.get(n)
            name = self.lib.macros[mid]["name"] if mid in self.lib.macros else tr("— vazio —")
            self._slot_tree(n).item(f"slot{n}", values=(f"F{n}", name), tags=() if mid else ("empty",))
        keep = [i for i in multi if t.exists(i)]
        if sel and t.exists(sel):
            t.selection_set([sel] + keep)
            t.focus(sel)
            p = t.parent(sel)
            if not p or t.item(p, "open"):   # see() abriria a pasta fechada: só rola se estiver visível
                t.see(sel)
        elif keep:
            t.selection_set(keep)
        if foc and t.exists(foc) and foc in keep:
            t.focus(foc)

    def _slot_tree(self, n):
        return self.slots_trees[0 if n <= 6 else 1]

    def select_macro(self, mid):
        t = self.lib_tree
        if mid and t.exists(mid):
            p = t.parent(mid)
            if p and not t.item(p, "open"):     # macro dentro de pasta fechada: abre a pasta
                t.item(p, open=True)
                self._set_folder_open(p, True)
            t.selection_set(mid)
            t.focus(mid)
            t.see(mid)
            self._load_editor(mid)

    def _lib_all(self):
        """Todas as linhas da biblioteca (pastas e macros, mesmo dentro de pasta fechada), na ordem."""
        t = self.lib_tree
        out = []
        for k in t.get_children(""):
            out.append(k)
            out += t.get_children(k)
        return out

    def _lib_selection(self):
        """Macros selecionadas na biblioteca, na ordem da lista (sem as pastas)."""
        sel = set(self.lib_tree.selection())
        return [mid for mid in self._lib_all() if mid in sel and not is_folder(mid)]

    def _save_lib(self):
        """Lê a ordem e as pastas da lista e grava no config.json."""
        t = self.lib_tree
        lay = [(k, [c for c in t.get_children(k) if c in self.lib.macros] if is_folder(k) else None)
               for k in t.get_children("")]
        self.lib.set_layout(lay)
        self.cfg["lib_order"] = list(self.lib.order)
        save_config(self.cfg)

    # -- pastas
    def _make_folder_icon(self):
        img = tk.PhotoImage(master=self.root, width=16, height=14)
        # contorno branco: a pasta aparece também na linha selecionada (fundo azul)
        img.put(PAL["on_primary"], to=(0, 1, 8, 4))       # aba (contorno)
        img.put(PAL["on_primary"], to=(0, 3, 16, 14))     # corpo (contorno)
        img.put(PAL["primary"], to=(1, 2, 7, 4))          # aba
        img.put(PAL["primary"], to=(1, 4, 15, 13))        # corpo, cantos retos
        img.put(PAL["on_primary"], to=(3, 6, 13, 7))      # friso
        return img

    def _set_folder_open(self, fid, is_open):
        f = self.lib.folders.get(fid)
        if f is not None and f["open"] != is_open:
            f["open"] = is_open
            save_config(self.cfg)

    def _on_folder_toggle(self, is_open):
        fid = self.lib_tree.focus()
        if is_folder(fid):
            self._set_folder_open(fid, is_open)

    def new_folder(self):
        """Cria uma pasta (no fim da lista) e já deixa o nome para digitar. As macros selecionadas
        entram nela."""
        self._commit_fields()
        sel = self._lib_selection() if len(self.lib_tree.selection()) > 1 else []
        order = [e for e, _ in self.lib.layout()]
        fid = self.lib.new_folder(self.lib.folder_name())
        pos = len(order)
        if sel:     # a pasta nasce onde estava a 1ª macro selecionada
            first = self.lib.folder_of(sel[0]) or sel[0]
            pos = order.index(first) + (1 if is_folder(first) else 0)
        order.insert(pos, fid)
        self.lib.order = order
        for mid in sel:
            self.lib.place(mid, folder=fid)
        self.cfg["lib_order"] = list(self.lib.order)
        save_config(self.cfg)
        self._refresh_library()
        t = self.lib_tree
        t.selection_set(fid)
        t.focus(fid)
        t.see(fid)
        self.rename_folder(fid)
        self._set_idle_status(tr("Pasta criada com {v0} macros. Digite o nome e aperte Enter.", v0=len(sel)) if sel else
                              tr("Pasta criada. Digite o nome e aperte Enter; depois arraste macros para dentro dela."))

    def rename_folder(self, fid=None):
        t = self.lib_tree
        fid = fid or t.focus()
        if not is_folder(fid) or not t.exists(fid):
            return "break"
        t.see(fid)
        t.update_idletasks()
        bbox = t.bbox(fid, "#0")
        if not bbox:
            return "break"
        x, y, w, h = bbox
        e = ttk.Entry(t)
        e.insert(0, self.lib.folders[fid]["name"])
        e.select_range(0, "end")
        e.place(x=x + 22, y=y, width=max(120, w - 24), height=h)
        e.focus_set()
        done = []

        def finish(save):
            if done:
                return
            done.append(1)
            name = e.get().strip()[:80]
            e.destroy()
            if save and name and fid in self.lib.folders:
                self.lib.folders[fid]["name"] = name
                save_config(self.cfg)
                self._refresh_library()
            t.focus_set()
        e.bind("<Return>", lambda ev: finish(True))
        e.bind("<KP_Enter>", lambda ev: finish(True))
        e.bind("<Escape>", lambda ev: (finish(False), "break")[1])
        e.bind("<FocusOut>", lambda ev: finish(True))
        return "break"

    def delete_folders(self, fids, ask=True):
        names = [self.lib.folders[f]["name"] for f in fids if f in self.lib.folders]
        if not names:
            return
        inside = [m for f in fids if f in self.lib.folders for m in self.lib.folders[f]["items"]
                  if m in self.lib.macros]
        choice = "keep"
        if ask:
            q = (tr("Excluir a pasta \"{v0}\"?", v0=names[0]) if len(names) == 1 else
                 tr("Excluir estas {v0} pastas?\n\n", v0=len(names)) + "\n".join("  • " + n for n in names[:12]))
            choice = FolderDeleteDialog(self, q, len(inside)).show()
            if not choice:
                return
        for f in fids:
            self.lib.remove_folder(f)
        if choice == "all" and inside:      # também manda as macros de dentro para macros\trash
            self._trash_macros(inside)
        self.cfg["lib_order"] = list(self.lib.order)
        save_config(self.cfg)
        self._refresh_library()
        if choice == "all" and inside:
            rows = [r for r in self._rows(self.lib_tree) if not is_folder(r)]
            if self.current_id not in self.lib.macros:
                if rows:
                    self.select_macro(rows[0])
                else:
                    self._load_editor(None)
            self._set_idle_status(tr("Pasta(s) excluída(s) e {v0} macro(s) enviada(s) para macros\\trash.", v0=len(inside)))
            return
        self._set_idle_status(tr("{v0} pastas excluídas (as macros continuam na biblioteca).", v0=len(names))
                              if len(names) > 1 else tr("Pasta \"{v0}\" excluída (as macros continuam na biblioteca).", v0=names[0]))

    def _trash_macros(self, mids):
        """Manda as macros para macros\\trash (dá para recuperar) e libera as teclas F delas."""
        for mid in mids:
            self.lib.trash(mid)
            self.undo.pop(mid, None)
            self.redo.pop(mid, None)
            for k in [k for k, v in self.slots.items() if v == mid]:
                del self.slots[k]
        if self.current_id in mids:
            self.current_id = None
        self.cfg["lib_order"] = list(self.lib.order)
        self._save_slots()

    def move_to_folder(self, fid, mids=None):
        """Põe as macros selecionadas na pasta (fid None = fora de pasta, logo depois da pasta de onde saíram)."""
        mids = mids if mids is not None else self._lib_selection()
        if not mids:
            return
        self._commit_fields()
        for mid in mids:
            if fid:
                self.lib.place(mid, folder=fid)
            else:
                old = self.lib.folder_of(mid)
                if old:
                    self.lib.place(mid, after=old)
        if fid:
            self.lib.folders[fid]["open"] = True
        self.cfg["lib_order"] = list(self.lib.order)
        save_config(self.cfg)
        self._refresh_library()
        self.lib_tree.selection_set(mids)
        self.lib_tree.see(mids[0])
        where = tr("na pasta \"{v0}\"", v0=self.lib.folders[fid]['name']) if fid else tr("fora de pasta")
        self._set_idle_status(tr("{v0} macros {where}.", v0=len(mids), where=where) if len(mids) > 1 else tr("Macro {where}.", where=where))

    def _lib_menu(self, e):
        t = self.lib_tree
        item = t.identify_row(e.y)
        if item and item not in t.selection():
            t.selection_set(item)
            t.focus(item)
        sel = t.selection()
        mids = self._lib_selection()
        menu = tk.Menu(t, tearoff=False)
        menu.add_command(label=tr("Nova pasta"), command=self.new_folder)
        if item and is_folder(item):
            menu.add_command(label=tr("Renomear pasta    F2"), command=lambda: self.rename_folder(item))
            menu.add_command(label=tr("Excluir pasta (as macros ficam)"),
                             command=lambda: self.delete_folders([f for f in sel if is_folder(f)] or [item]))
        if mids:
            sub = tk.Menu(menu, tearoff=False)
            for fid, kids in self.lib.layout():
                if kids is not None:
                    sub.add_command(label=self.lib.folders[fid]["name"], command=lambda f=fid: self.move_to_folder(f, mids))
            if sub.index("end") is not None:
                menu.add_cascade(label=tr("Mover para a pasta"), menu=sub)
            if any(self.lib.folder_of(m) for m in mids):
                menu.add_command(label=tr("Tirar da pasta"), command=lambda: self.move_to_folder(None, mids))
        try:
            menu.tk_popup(e.x_root, e.y_root)
        finally:
            menu.grab_release()
        return "break"

    # -- seleção nas listas (biblioteca e passos) como no Explorador de Arquivos
    def _bind_list_keys(self, t):
        t.bind("<Control-a>", lambda e: self._tv_select_all(t))
        t.bind("<Control-A>", lambda e: self._tv_select_all(t))
        t.bind("<Control-Button-1>", lambda e: self._tv_ctrl_click(t, e))
        t.bind("<Shift-Button-1>", lambda e: self._tv_shift_click(t, e))
        for key, where in (("Up", -1), ("Down", 1), ("Home", "first"), ("End", "last"),
                           ("Prior", "pgup"), ("Next", "pgdn")):
            t.bind(f"<{key}>", lambda e, w=where: self._tv_nav(t, w, False))
            t.bind(f"<Shift-{key}>", lambda e, w=where: self._tv_nav(t, w, True))

    def _tv_click(self, t, e):
        if t.identify_region(e.x, e.y) in ("cell", "tree"):
            item = t.identify_row(e.y)
            if item:
                self.anchors[t] = item

    def _tv_ctrl_click(self, t, e):
        self._lib_drag = None
        item = t.identify_row(e.y)
        if item:
            if item in t.selection():
                t.selection_remove(item)
            else:
                t.selection_add(item)
            t.focus(item)
            self.anchors[t] = item
            t.focus_set()
        return "break"

    @staticmethod
    def _rows(t):
        """Linhas visíveis na ordem da tela (entra nos grupos abertos)."""
        out = []

        def walk(parent):
            for k in t.get_children(parent):
                out.append(k)
                if t.item(k, "open"):
                    walk(k)
        walk("")
        return out

    def _tv_select_range(self, t, item):
        kids = self._rows(t)
        anchor = self.anchors.get(t)
        if anchor not in kids:
            sel = [k for k in kids if k in set(t.selection())]
            anchor = t.focus() if t.focus() in kids else (sel[0] if sel else item)
            self.anchors[t] = anchor
        a, b = sorted((kids.index(anchor), kids.index(item)))
        t.selection_set(kids[a:b + 1])
        t.focus(item)
        t.see(item)

    def _tv_shift_click(self, t, e):
        self._lib_drag = None
        item = t.identify_row(e.y)
        if item:
            self._tv_select_range(t, item)
            t.focus_set()
        return "break"

    def _tv_nav(self, t, where, extend):
        """Setas, Home/End e PgUp/PgDn; com Shift, seleciona do ponto marcado até o destino."""
        kids = self._rows(t)
        if not kids:
            return "break"
        selset = set(t.selection())
        sel = [k for k in kids if k in selset]
        foc = t.focus()
        if foc not in kids:
            foc = (sel[0] if where in (-1, "first", "pgup") else sel[-1]) if sel else None
        if foc is None:
            i = 0 if where not in ("last",) else len(kids) - 1
        elif where == "first":
            i = 0
        elif where == "last":
            i = len(kids) - 1
        elif where in ("pgup", "pgdn"):
            try:
                row_h = int(ttk.Style(t).lookup("Treeview", "rowheight")) or 20
            except (tk.TclError, ValueError):
                row_h = 20
            page = max(1, t.winfo_height() // row_h - 2)
            i = kids.index(foc) + (page if where == "pgdn" else -page)
        else:
            i = kids.index(foc) + where
        target = kids[max(0, min(len(kids) - 1, i))]
        if extend:
            self._tv_select_range(t, target)
        else:
            t.selection_set(target)
            t.focus(target)
            t.see(target)
            self.anchors[t] = target
        return "break"

    def _tv_select_all(self, t):
        kids = self._rows(t)
        if kids:
            t.selection_set(kids)
            if t.focus() not in kids:
                t.focus(kids[0])
        return "break"

    # -- arrastar macros na biblioteca para mudar a ordem
    def _lib_press(self, e):
        t = self.lib_tree
        self._lib_drag = None
        if t.identify_region(e.x, e.y) not in ("cell", "tree"):
            return None
        item = t.identify_row(e.y)
        if not item:
            return None
        self.anchors[t] = item
        sel = t.selection()
        self._lib_drag = {"item": item, "y": e.y, "active": False,
                          "keep": item in sel and len(sel) > 1}
        if self._lib_drag["keep"]:
            # clicou numa macro de um grupo selecionado: mantém o grupo para arrastar junto
            t.focus(item)
            t.focus_set()
            return "break"
        return None

    def _lib_motion(self, e):
        d = self._lib_drag
        t = self.lib_tree
        if not d:
            return None
        if not d["active"]:
            if abs(e.y - d["y"]) < 6:
                return "break"
            d["active"] = True
            sel = set(t.selection())
            if is_folder(d["item"]):          # pasta: arrasta só ela (com o que tem dentro)
                d["moving"] = [d["item"]]
            elif d["item"] in sel:
                d["moving"] = [k for k in self._lib_all() if k in sel and not is_folder(k)]
            else:
                d["moving"] = [d["item"]]
            d["drop"] = None
            t.configure(cursor="sb_v_double_arrow")
        h = t.winfo_height()
        if e.y < 12:
            t.yview_scroll(-1, "units")
        elif e.y > h - 12:
            t.yview_scroll(1, "units")
        self._show_drop(self._lib_drop_at(max(1, min(h - 2, e.y))))
        return "break"

    def _lib_drop_at(self, y):
        """Onde soltar: (alvo, "before" | "after" | "into" | "into_first" | "end") ou None."""
        t, d = self.lib_tree, self._lib_drag
        moving = d["moving"]
        target = t.identify_row(y)
        rows = self._rows(t)
        if not target:
            return ("", "end") if rows and y > 0 else None
        if target in moving or t.parent(target) in moving:
            return None
        bx, by, bw, bh = t.bbox(target) or (0, y, 0, 1)
        rel = (y - by) / max(1, bh)
        if is_folder(moving[0]):              # pasta só fica no nível de cima
            if t.parent(target):
                target = t.parent(target)
                return (target, "after")
            return (target, "before" if rel < 0.5 else "after")
        if is_folder(target):
            if rel < 0.25:
                return (target, "before")
            if rel > 0.75:
                if t.item(target, "open") and t.get_children(target):
                    return (target, "into_first")
                return (target, "after")
            return (target, "into")
        first = moving[0]
        up = first in rows and target in rows and rows.index(target) < rows.index(first)
        return (target, "before" if up else "after")

    def _show_drop(self, drop):
        t, d = self.lib_tree, self._lib_drag
        if d.get("drop_row") and t.exists(d["drop_row"]):
            t.item(d["drop_row"], tags=("folder",))
        d["drop_row"] = None
        self.drop_line.place_forget()
        d["drop"] = drop
        if not drop:
            return
        target, where = drop
        if where == "into":
            t.item(target, tags=("folder", "drop"))
            d["drop_row"] = target
            return
        if where == "end":
            rows = self._rows(t)
            bb = t.bbox(rows[-1]) if rows else None
            y = bb[1] + bb[3] if bb else 0
            x = 0
        else:
            bb = t.bbox(target)
            if not bb:
                return
            y = bb[1] + (bb[3] if where in ("after", "into_first") else 0)
            if where == "after" and is_folder(target) and t.item(target, "open"):
                kids = t.get_children(target)    # depois da pasta aberta = depois do último de dentro
                kb = t.bbox(kids[-1]) if kids else None
                if kb:
                    y = kb[1] + kb[3]
            x = 20 if (t.parent(target) or where == "into_first") else 0
        self.drop_line.place(x=x, y=max(0, y - 1), relwidth=1.0, height=2)
        self.drop_line.lift()

    def _lib_apply_drop(self, moving, drop):
        t = self.lib_tree
        target, where = drop
        if where == "end":
            parent, ref = "", None
        elif where in ("into", "into_first"):
            parent, ref = target, None
        else:
            parent, ref = t.parent(target), target
        kids = [k for k in t.get_children(parent) if k not in moving]
        if where == "into_first":
            pos = 0
        elif ref is None:
            pos = len(kids)
        else:
            pos = kids.index(ref) + (1 if where == "after" else 0)
        kids[pos:pos] = moving
        for i, k in enumerate(kids):
            t.move(k, parent, i)
        if parent:
            t.item(parent, open=True)
            self.lib.folders[parent]["open"] = True
        return parent

    def _lib_release(self, e):
        d, self._lib_drag = self._lib_drag, None
        t = self.lib_tree
        if not d:
            return None
        if d["active"]:
            t.configure(cursor="")
            drop = d.get("drop")
            self._lib_drag = d
            self._show_drop(None)       # apaga a linha azul / o destaque da pasta
            self._lib_drag = None
            if drop:
                before = self.lib.layout()
                parent = self._lib_apply_drop(d["moving"], drop)
                self._save_lib()
                if self.lib.layout() != before:
                    self._refresh_library()
                    t.selection_set(d["moving"])
                    t.focus(d["item"])
                    n = len(d["moving"])
                    if is_folder(d["item"]):
                        msg = tr("Pasta movida. A nova ordem fica salva.")
                    elif parent:
                        where = tr("na pasta \"{v0}\"", v0=self.lib.folders[parent]['name'])
                        msg = tr("{n} macros {where}.", n=n, where=where) if n > 1 else tr("Macro {where}. A nova ordem fica salva.", where=where)
                    else:
                        msg = tr("{n} macros movidas.", n=n) if n > 1 else tr("Macro movida. A nova ordem fica salva.")
                    self._set_idle_status(msg)
            return "break"
        if d["keep"]:  # clique sem arrastar num grupo: fica só ela, como no Explorador
            t.selection_set(d["item"])
            t.focus(d["item"])
        return None

    def _on_lib_select(self, _e=None):
        sel = self.lib_tree.selection()
        if not sel:
            self._update_lib_count()
            return
        if len(sel) == 1:
            self.anchors[self.lib_tree] = sel[0]
        # o editor mostra a macro em que você clicou por último (ou a primeira selecionada)
        macros = [i for i in sel if not is_folder(i)]
        if not macros:          # só pasta(s) selecionada(s): o editor continua com a macro de antes
            self._update_lib_count()
            return
        foc = self.lib_tree.focus()
        mid = foc if foc in macros else (self.current_id if self.current_id in macros else macros[0])
        if mid != self.current_id:
            self._commit_fields()
            self._load_editor(mid)
        self._update_lib_count()

    def _update_lib_count(self):
        n = len(self._lib_selection())
        text = (tr(" Biblioteca de macros — {n} selecionadas ", n=n) if n > 1 else tr(" Biblioteca de macros "))
        self.lib_frame.band_label.configure(text=text.strip().upper())

    def _on_slot_select(self, tree=None):
        tree = tree or self.slots_trees[0]
        sel = tree.selection()
        if sel:
            for other in self.slots_trees:      # uma tecla selecionada por vez (nas duas colunas)
                if other is not tree and other.selection():
                    other.selection_set(())
            mid = self.slots.get(int(sel[0][4:]))
            if mid:
                self.select_macro(mid)

    def clear_selected_slot(self):
        sel = [i for st in self.slots_trees for i in st.selection()]
        if not sel:
            messagebox.showinfo(APP_NAME, tr("Clique primeiro na tecla (F1–F12) que quer liberar."))
            return
        n = int(sel[0][4:])
        if n in self.slots:
            del self.slots[n]
            self._save_slots()
            self._refresh_library()
            self._load_editor(self.current_id)

    def clear_all_slots(self):
        if not self.slots:
            self._set_idle_status(tr("Nenhuma tecla F1–F12 tem macro."))
            return
        if not messagebox.askyesno(APP_NAME, tr("Tirar as macros de todas as teclas F1–F12 ({v0} ocupadas)?\n\nAs macros continuam na biblioteca; só as teclas ficam livres.", v0=len(self.slots))):
            return
        self.slots.clear()
        self._save_slots()
        self._refresh_library()
        self._load_editor(self.current_id)
        self._set_idle_status(tr("Teclas F1–F12 liberadas. Para encaixar de novo: campo \"Atalho\" no editor."))

    def _on_slot_combo(self, _e=None):
        mid = self.current_id
        if not mid:
            return
        v = self.slot_var.get()
        n = int(v[1:]) if v.startswith("F") else None
        if n and self.slots.get(n) not in (None, mid):
            other = self.lib.macros.get(self.slots[n], {}).get("name", "?")
            if not messagebox.askyesno(APP_NAME, tr("F{n} já está com \"{other}\". Trocar por esta macro?", n=n, other=other)):
                cur = self._slot_of(mid)
                self.slot_var.set(f"F{cur}" if cur else "—")
                return
        for k in [k for k, v2 in self.slots.items() if v2 == mid]:
            del self.slots[k]
        if n:
            self.slots[n] = mid
        self._save_slots()
        self._refresh_library()

    def new_empty_macro(self):
        self._commit_fields()
        t = self.lib_tree
        foc = t.focus()       # pasta ABERTA selecionada (ou a pasta aberta da macro selecionada): entra nela
        fid = foc if is_folder(foc) else self.lib.folder_of(foc)
        if fid and not (t.exists(fid) and t.item(fid, "open")):
            fid = None        # pasta fechada: a macro nova fica fora, no fim (e nenhuma pasta abre)
        mid = self.lib.add(new_macro(self.lib.next_name(), [], screen_info()))
        if fid:
            self.lib.place(mid, folder=fid)
            self.cfg["lib_order"] = list(self.lib.order)
            save_config(self.cfg)
        self._refresh_library()
        self.select_macro(mid)
        self.name_entry.focus_set()
        self.name_entry.select_range(0, "end")

    def _targets(self):
        """Macros selecionadas; se nenhuma, a que está no editor."""
        sel = [mid for mid in self._lib_selection() if mid in self.lib.macros]
        if not sel and self.current_id in self.lib.macros:
            sel = [self.current_id]
        return sel

    def duplicate_macro(self):
        sel = self._targets()
        if not sel:
            return
        self._commit_fields()
        new_ids = []
        for src in sel:
            m = self.lib.macros[src]
            d = copy.deepcopy(m)
            d["name"] = m["name"] + tr(" (cópia)")
            d["created"] = datetime.now().isoformat(timespec="seconds")
            new_ids.append(self.lib.add(d))
            self.lib.place(new_ids[-1], after=src)     # a cópia fica logo abaixo da original
        self.cfg["lib_order"] = list(self.lib.order)
        save_config(self.cfg)
        self._refresh_library()
        self.select_macro(new_ids[0])
        if len(new_ids) > 1:
            self.lib_tree.selection_set(new_ids)
            self._set_idle_status(tr("{v0} macros duplicadas.", v0=len(new_ids)))

    def delete_macro(self):
        fsel = [i for i in self.lib_tree.selection() if is_folder(i)]
        sel = self._lib_selection() if fsel else self._targets()
        if fsel and not sel:            # só pastas: apaga as pastas, as macros ficam
            self.delete_folders(fsel)
            return
        if not sel:
            return
        names = [self.lib.macros[mid]["name"] for mid in sel]
        if len(sel) == 1:
            q = tr("Excluir \"{v0}\"?", v0=names[0])
        else:
            lista = "\n".join("  • " + n for n in names[:12])
            if len(names) > 12:
                lista += tr("\n  … e mais {v0}", v0=len(names) - 12)
            q = tr("Excluir estas {v0} macros?\n\n{lista}", v0=len(sel), lista=lista)
        if fsel:
            q += (tr("\n\nE {v0} pasta(s): ", v0=len(fsel)) + ", ".join(self.lib.folders[f]["name"] for f in fsel)
                  + tr(" (macros de dentro que não estão na lista acima ficam na biblioteca)."))
        if not messagebox.askyesno(APP_NAME, q + tr("\n\nOs arquivos vão para a pasta macros\\trash "
                                   "(dá para recuperar).")):
            return
        if fsel:
            self.delete_folders(fsel, ask=False)
        rows = [r for r in self._rows(self.lib_tree) if not is_folder(r)]   # macros visíveis
        vis = [rows.index(mid) for mid in sel if mid in rows]
        idx = min(vis) if vis else 0
        for mid in sel:
            self.lib.trash(mid)
            self.undo.pop(mid, None)
            self.redo.pop(mid, None)
            for k in [k for k, v in self.slots.items() if v == mid]:
                del self.slots[k]
        self.cfg["lib_order"] = list(self.lib.order)
        self._save_slots()
        self.current_id = None
        self.lib_tree.selection_set(())
        self._refresh_library()
        # seleciona a macro visível mais próxima (não abre pasta fechada)
        rows = [r for r in self._rows(self.lib_tree) if not is_folder(r)]
        if rows:
            self.select_macro(rows[min(idx, len(rows) - 1)])
        else:
            self._load_editor(None)
        self._update_lib_count()
        if len(sel) > 1:
            self._set_idle_status(tr("{v0} macros enviadas para macros\\trash.", v0=len(sel)))

    def import_macros(self):
        self.hooks.paused += 1
        try:
            paths = filedialog.askopenfilenames(parent=self.root, title=tr("Importar macros"),
                                                filetypes=[(tr("Macros (JSON)"), "*.json"), (tr("Todos"), "*.*")])
        finally:
            self.hooks.paused -= 1
        ok, errs, last = 0, [], None
        for p in paths:
            try:
                with open(p, encoding="utf-8") as f:
                    m = normalize_macro(json.load(f))
                last = self.lib.add(m)
                ok += 1
            except Exception as e:
                errs.append(f"{os.path.basename(p)}: {e}")
        if paths:
            self._refresh_library()
            if last:
                self.select_macro(last)
            msg = tr("{ok} macro(s) importada(s).", ok=ok)
            if errs:
                msg += tr("\n\nNão importadas:\n") + "\n".join(errs[:10])
            messagebox.showinfo(APP_NAME, msg)

    def export_macro(self):
        sel = self._targets()
        if len(sel) > 1:
            return self._export_many(sel)
        m = self._cur()
        if not m:
            return
        self._commit_fields()
        safe_name = re.sub(r'[<>:"/\\|?*]+', "_", m["name"]).strip() or "macro"
        self.hooks.paused += 1
        try:
            p = filedialog.asksaveasfilename(parent=self.root, title=tr("Exportar macro"), initialfile=safe_name + ".json",
                                             defaultextension=".json", filetypes=[(tr("Macros (JSON)"), "*.json")])
        finally:
            self.hooks.paused -= 1
        if p:
            try:
                write_atomic(p, dump_macro(m))
                self._set_idle_status(tr("Exportada para {p}", p=p))
            except Exception as e:
                messagebox.showerror(APP_NAME, tr("Não consegui exportar: {e}", e=e))

    def _export_many(self, sel):
        """Várias macros: escolhe uma pasta e grava um .json por macro (sem sobrescrever)."""
        self._commit_fields()
        self.hooks.paused += 1
        try:
            folder = filedialog.askdirectory(parent=self.root, title=tr("Exportar {v0} macros para a pasta", v0=len(sel)))
        finally:
            self.hooks.paused -= 1
        if not folder:
            return
        ok, errs = 0, []
        for mid in sel:
            m = self.lib.macros[mid]
            base = re.sub(r'[<>:"/\\|?*]+', "_", m["name"]).strip() or "macro"
            p, n = os.path.join(folder, base + ".json"), 2
            while os.path.exists(p):
                p, n = os.path.join(folder, f"{base} ({n}).json"), n + 1
            try:
                write_atomic(p, dump_macro(m))
                ok += 1
            except Exception as e:
                errs.append(f"{m['name']}: {e}")
        if errs:
            messagebox.showerror(APP_NAME, tr("{ok} exportada(s). Falharam:\n", ok=ok) + "\n".join(errs[:10]))
        else:
            self._set_idle_status(tr("{ok} macros exportadas para {folder}", ok=ok, folder=folder))

    # ------------------------------------------------------------- editor
    def _load_editor(self, mid):
        self._loading = True
        try:
            self.current_id = mid
            m = self._cur()
            state = ["!disabled"] if m else ["disabled"]
            for w in (self.name_entry, self.slot_combo, self.mmode_combo, self.done_sound_cb):
                w.state(state)
            self.done_sound_var.set(bool(m and m.get("done_sound")))
            if m:
                self.slot_combo.state(["readonly"])
                self.mmode_combo.state(["readonly"])
                self.mmode_var.set(MOUSE_MODE_LABELS[m.get("mouse_mode", "auto")])
                n = self._slot_of(mid)
                self.name_var.set(m["name"])
                self.slot_var.set(f"F{n}" if n else "—")
                self.repeat_var.set(str(m["repeat"]))
                self.rwait_var.set(str(m["repeat_wait_ms"]))
                self.swait_var.set(str(m["start_wait_ms"]))
            else:
                for v in (self.name_var, self.slot_var, self.repeat_var, self.rwait_var, self.swait_var,
                          self.mmode_var):
                    v.set("")
            self._rebuild_steps(keep_view=False)
        finally:
            self._loading = False

    def _commit_fields(self):
        m = self._cur()
        if not m or self._loading:
            return
        changes = {}
        name = self.name_var.get().strip()
        if not name:
            self.name_var.set(m["name"])
        elif name != m["name"]:
            changes["name"] = name
        for key, var in (("repeat", self.repeat_var), ("repeat_wait_ms", self.rwait_var),
                         ("start_wait_ms", self.swait_var)):
            try:
                v = _to_int(var.get(), key, 0)
            except ValueError:
                var.set(str(m[key]))
                continue
            var.set(str(v))
            if v != m[key]:
                changes[key] = v
        mm = next((k for k, lbl in MOUSE_MODE_LABELS.items() if lbl == self.mmode_var.get()), None)
        if mm and mm != m.get("mouse_mode", "auto"):
            changes["mouse_mode"] = mm
        if changes:
            self._push_undo()
            m.update(changes)
            self._save_current()
            if "name" in changes:
                self._refresh_library()

    @staticmethod
    def _group_text(st):
        """Texto da coluna Grupo(s): nome do bloco (ou o tipo, se não tiver nome)."""
        if st["type"] in BLOCK_TYPES:
            return st.get("name") or BLOCK_NAMES[st["type"]]
        if st["type"] == "else":
            return tr("Senão")
        return ""

    def _inner_info(self, steps, i, pairs):
        """(passos dentro, soma das esperas) de um bloco fechado; None se aberto."""
        st = steps[i]
        if st["type"] not in BLOCK_TYPES or not st.get("collapsed") or i not in pairs:
            return None
        e = pairs[i]
        return e - i - 1, sum(s["wait"] for s in steps[i + 1:e + 1])

    def _step_view(self, i, st, t, inner=None):
        typ = st["type"]
        x, y, det = st.get("x", ""), st.get("y", ""), ""
        if typ in BLOCK_TYPES:
            tag = "block"
            if typ == "group":
                act = tr("Grupo")
            elif typ == "for":
                act = tr("Repetir {n}×", n=st["count"]) if st["count"] else tr("Repetir sem parar")
            elif typ == "when":
                act = tr("Quando (até {v0} ms)", v0=st["limit"])
                det = cond_summary(st["cond"]) + tr("  ·  a cada {v0} ms", v0=st["every"])
            else:
                act = tr("Se (condição)") if typ == "if" else tr("Enquanto (condição)")
                det = cond_summary(st["cond"])
            if inner:
                det = (det + "  ·  " if det else "") + tr("▸ {v0} passo(s) escondido(s), {v1} ms", v0=inner[0], v1=inner[1])
            return (i + 1, fmt_s(t), st["wait"], act, "", "", det), tag
        if typ == "end":
            return (i + 1, fmt_s(t), st["wait"], tr("fim do bloco"), "", "", ""), "end"
        if typ == "else":
            return (i + 1, fmt_s(t), st["wait"], tr("Senão"), "", "",
                    tr("↓ roda quando a condição for falsa (ou o tempo do Quando acabar)")), "else"
        if typ == "set_var":
            return (i + 1, fmt_s(t), st["wait"], tr("Variável: definir"), "", "",
                    f"{st['name']} = {st['value'] if st['value'] != '' else chr(34) * 2}"), "var"
        if typ == "add_var":
            return (i + 1, fmt_s(t), st["wait"], tr("Variável: somar"), "", "",
                    f"{st['name']} {'+' if st['amount'] >= 0 else '−'} {format_number(abs(st['amount']))}"), "var"
        if typ == "read_var":
            key = {"text": "{name} ← texto em {r}", "digits": "{name} ← números em {r}",
                   "icons": "{name} ← ícones em {r}", "bar": "{name} ← barra (%) em {r}"}[st.get("mode", "text")]
            det = tr(key, name=st["name"], r=region_summary(st["region"]))
            if st.get("profile"):
                det += "  · " + tr("perfil {p}", p=st["profile"])
            if st.get("pick"):
                det += "  · " + tr("pega {p}", p=st["pick"])
            if st.get("roman"):
                det += "  · " + tr("romanos → número")
            return (i + 1, fmt_s(t), st["wait"], tr("Variável: ler da tela"), "", "", det), "var"
        if typ == "goto":
            return (i + 1, fmt_s(t), st["wait"], tr("Ir para o passo #{v0}", v0=st['target']), "", "",
                    tr("↺ continua a partir do passo #%d") % st["target"]), "goto"
        if typ == "move":
            act, tag = (tr("Mover câmera") if st.get("cam") else tr("Mover mouse")), "move"
            if st.get("cam") and "dx" in st:
                det = f"Δx {st['dx']:+d}   Δy {st['dy']:+d}"
        elif typ in ("mouse_down", "mouse_up"):
            act = (tr("Botão {b} ↓ apertar", b=BUTTON_PT[st["button"]]) if typ == "mouse_down"
                   else tr("Botão {b} ↑ soltar", b=BUTTON_PT[st["button"]]))
            tag = "mouse"
        elif typ == "wheel":
            d = st["delta"]
            if st["horizontal"]:
                act = tr("Rolagem →") if d > 0 else tr("Rolagem ←")
            else:
                act = tr("Rolagem ↑") if d > 0 else tr("Rolagem ↓")
            det, tag = tr("{v0:g} clique(s) da roda  (valor {d})", v0=abs(d) / 120, d=d), "wheel"
        elif typ in KEY_TYPES:
            act = tr("Tecla ↓ apertar") if typ == "key_down" else tr("Tecla ↑ soltar")
            det, tag = key_name(st["vk"], st["scan"], st["ext"]), "key"
        else:
            act, tag = tr("Só esperar"), "wait"
        if typ != "move" and st.get("cam"):
            det = (det + "  ·  " if det else "") + tr("na câmera (sem posicionar)")
        return (i + 1, fmt_s(t), st["wait"], act, x, y, det), tag

    def _row_tags(self, tag, ctx):
        """Tags da linha: dentro de grupo, o fundo vem da cor do grupo (o Senão continua âmbar);
        fim de bloco e movimentos mantêm o texto apagado."""
        if ctx is None or tag == "else":
            return (tag,)
        hue, level, header = ctx
        name = f"grp{hue}_{min(level, 3)}_{'h' if header else 'b'}"
        if name not in self._grp_tags:
            self.steps_tree.tag_configure(name, background=group_tint(hue, level, header))
            self._grp_tags.add(name)
        ink = {"end": "endink", "move": "move"}.get(tag)
        return (name, ink) if ink else (name,)

    def _rebuild_steps(self, keep_view=True, select=None):
        tree = self.steps_tree
        y0 = tree.yview()[0] if keep_view else 0.0
        old_sel = set(tree.selection()) if select is None else {str(i) for i in select}
        old_focus = tree.focus()
        tree.delete(*tree.get_children())
        m = self._cur()
        if m:
            show_moves = self.show_moves.get()
            steps = m["steps"]
            pairs, _ = block_pairs(steps)
            else_ok = set(else_map(steps).values())
            parents = [""]
            t = 0
            gctx = step_group_ctx(steps, pairs)
            for i, st in enumerate(steps):
                t += st["wait"]
                typ = st["type"]
                if typ == "end" and len(parents) > 1 and parents[-1].startswith("e"):
                    parents.pop()          # fim do Se: sai do "Senão" e volta para o nível do Se
                if typ == "move" and not show_moves:
                    continue
                vals, tag = self._step_view(i, st, t, self._inner_info(steps, i, pairs))
                if typ == "end" and i in pairs:
                    vals = vals[:3] + (self._end_label(steps[pairs[i]]),) + vals[4:]
                parent = parents[-1][1:] if parents[-1].startswith("e") else parents[-1]
                tree.insert(parent, "end", iid=str(i), text=self._group_text(st), values=vals,
                            tags=self._row_tags(tag, gctx[i]), open=not st.get("collapsed"))
                if typ in BLOCK_TYPES and i in pairs:
                    parents.append(str(i))
                elif typ == "else" and i in else_ok:
                    parents.append("e" + str(i))   # os passos do Senão ficam dentro da linha Senão
                elif typ == "end" and len(parents) > 1:
                    parents.pop()
            visible = set(self._rows(tree))
            keep = [i for i in old_sel if i in visible]
            if keep:
                tree.selection_set(keep)
                if select is None and old_focus in keep:
                    tree.focus(old_focus)
                else:
                    tree.focus(min(keep, key=int))
        tree.update_idletasks()
        tree.yview_moveto(y0)
        if select:
            first = str(min(select))
            if tree.exists(first) and first in set(self._rows(tree)):
                tree.see(first)
        self._update_info()

    @staticmethod
    def _end_label(start):
        name = start.get("name") or BLOCK_NAMES[start["type"]]
        if start["type"] in ("while", "for"):
            return tr("fim: {name}  ↺ volta ao início", name=name)
        return tr("fim: {name}", name=name)

    def _on_group_toggle(self, opened):
        """Abrir/fechar um grupo (setinha, ← →): guarda no arquivo, sem entrar no Desfazer."""
        tree = self.steps_tree
        iid = tree.focus()
        m = self._cur()
        if not m or not iid or not iid.isdigit():
            return
        i = int(iid)
        st = m["steps"][i]
        if st["type"] not in BLOCK_TYPES:
            return
        if opened:
            st.pop("collapsed", None)
        else:
            st["collapsed"] = True
            # o que estava selecionado lá dentro deixa de estar (a linha do grupo representa tudo)
            hidden = [k for k in tree.selection() if k != iid and self._is_descendant(tree, k, iid)]
            if hidden:
                tree.selection_remove(hidden)
                tree.selection_add(iid)
        self._save_current()
        self._update_rows(i, i)

    @staticmethod
    def _is_descendant(tree, item, ancestor):
        p = tree.parent(item)
        while p:
            if p == ancestor:
                return True
            p = tree.parent(p)
        return False

    def _refresh_times(self):
        """Atualiza só as colunas de tempo (mais rápido que reconstruir)."""
        m = self._cur()
        if not m:
            return
        tree = self.steps_tree
        t = 0
        for i, st in enumerate(m["steps"]):
            t += st["wait"]
            iid = str(i)
            if tree.exists(iid):
                tree.set(iid, "t", fmt_s(t))
                tree.set(iid, "wait", st["wait"])
        self._update_info()

    def _update_info(self):
        m = self._cur()
        if not m:
            self.info_var.set(tr("Nenhuma macro selecionada. Grave uma com {v0} ou clique em \"Nova\".", v0=self.hk_name('record')))
            return
        steps = m["steps"]
        total = macro_duration_ms(m)
        parts = [tr("{v0} passos", v0=len(steps)), tr("{v0} por execução", v0=fmt_dur(total))]
        moves = sum(1 for s in steps if s["type"] == "move")
        if moves and not self.show_moves.get():
            parts.append(tr("{moves} movimentos ocultos", moves=moves))
        scr = m.get("screen")
        if scr:
            parts.append(tr("tela {w}×{h}", w=scr.get("w"), h=scr.get("h")) + (f", {scr['dpi']} dpi" if scr.get("dpi") else ""))
        sel = self._sel_indices()
        if sel:
            parts.append(tr("{n} selecionado(s)", n=len(sel)))
        self.info_var.set("  ·  ".join(parts))

    def _toggle_done_sound(self):
        m = self._cur()
        if not m or self._loading:
            return
        v = self.done_sound_var.get()
        if v != m.get("done_sound", False):
            self._push_undo()
            m["done_sound"] = v
            self._save_current()
            if v:
                beep("done")  # amostra do som
            self._set_idle_status(tr("Som ao concluir ligado nesta macro.") if v
                                  else tr("Som ao concluir desligado nesta macro."))

    def _toggle_moves(self):
        self.cfg["show_moves"] = self.show_moves.get()
        save_config(self.cfg)
        self._rebuild_steps(keep_view=False)

    def _toggle_hotkeys(self):
        self.cfg["hotkeys_enabled"] = self.hotkeys_var.get()
        self.hooks.hotkeys_enabled = self.cfg["hotkeys_enabled"]
        save_config(self.cfg)
        if self.hooks.mode == "idle":
            self._set_idle_status()

    def _steps_right_click(self, ev):
        """Botão direito num passo = botão Inserir (o passo novo entra depois dele; num bloco aberto,
        no começo do bloco). Em área vazia da lista: insere no fim."""
        tree = self.steps_tree
        if not self._cur():
            return "break"
        row = tree.identify_row(ev.y)
        if row:
            if row not in tree.selection():
                tree.selection_set(row)
            tree.focus(row)
            self.anchors[tree] = row
        else:
            tree.selection_set(())
        tree.focus_set()
        self.insert_step()
        return "break"

    def _on_steps_double(self, ev):
        tree = self.steps_tree
        if tree.identify_region(ev.x, ev.y) not in ("cell", "tree"):
            return
        row = tree.identify_row(ev.y)
        if not row:
            return "break"
        tree.selection_set(row)
        tree.focus(row)
        self.anchors[tree] = row
        col = tree.identify_column(ev.x)
        st = self._cur()["steps"][int(row)] if self._cur() else None
        if col == "#0" and st:
            self._group_column_double(row, st)
        elif col == "#3":
            self._inline_edit_wait(row)
        elif st and st["type"] == "end":
            self._set_idle_status(tr("Linha de fim do bloco: use ↑/↓ para mudar onde o bloco termina, "
                                  "ou Delete para desfazer o bloco (os passos de dentro ficam)."))
        elif col == "#7" and st and st["type"] in COND_BLOCKS:
            self.edit_condition(int(row))
        elif col in ("#4", "#7") and st and st["type"] in ("goto", "for"):
            self._inline_edit(row, "#7")
        elif col in ("#5", "#6") and st and st["type"] in MOUSE_TYPES:
            self._inline_edit(row, col)
        elif col == "#7" and st and st["type"] in KEY_TYPES:
            self._inline_edit_key(row)
        elif col == "#7" and st and (st["type"] == "wheel" or (st["type"] == "move" and "dx" in st)):
            self._inline_edit(row, col)
        else:
            self.edit_step()
        return "break"

    def _inline_edit_wait(self, iid):
        self._inline_edit(iid, "#3")

    def _inline_entry(self, iid, col):
        tree = self.steps_tree
        if not self._cur() or not tree.exists(iid):
            return None
        tree.see(iid)
        tree.update_idletasks()
        bbox = tree.bbox(iid, col)
        if not bbox:
            return None
        x, y, w, h = bbox
        left = col in ("#7", "#0")
        e = ttk.Entry(tree, justify="left" if left else "right")
        e.place(x=x, y=y, width=max(w, 120 if left else w), height=h)
        e.focus_set()
        return e

    def _inline_edit(self, iid, col):
        """Edita direto na célula: Grupo(s) (#0: nome do bloco), Espera (#3), X (#5), Y (#6) ou
        Detalhe (#7: Δx Δy / rolagem / destino do "Ir para" / vezes do "Repetir")."""
        tree = self.steps_tree
        m = self._cur()
        if not m or not tree.exists(iid):
            return
        idx = int(iid)
        st = m["steps"][idx]
        if col == "#0":
            initial = st.get("name") or BLOCK_NAMES[st["type"]]
        elif col == "#3":
            initial = str(st["wait"])
        elif st["type"] == "goto":
            initial = str(st["target"])
        elif st["type"] == "for":
            initial = str(st["count"])
        elif col == "#5":
            initial = str(st["x"])
        elif col == "#6":
            initial = str(st["y"])
        elif st["type"] == "wheel":
            initial = str(st["delta"])
        else:
            initial = f"{st['dx']} {st['dy']}"
        e = self._inline_entry(iid, col)
        if e is None:
            return
        e.insert(0, initial)
        e.select_range(0, "end")
        state = {"done": False}

        def parse(txt):
            if col == "#0":
                name = txt.strip()[:80]
                return {"name": "" if name == BLOCK_NAMES[st["type"]] else name}
            if col == "#3":
                return {"wait": _to_int(txt, tr("Espera"), 0)}
            if col == "#5":
                return {"x": _to_int(txt, "X")}
            if col == "#6":
                return {"y": _to_int(txt, "Y")}
            if st["type"] == "goto":
                return {"target": _to_int(txt, tr("Passo de destino"), 1, len(m["steps"]))}
            if st["type"] == "for":
                return {"count": _to_int(txt, tr("Vezes"), 0)}
            if st["type"] == "wheel":
                v = _to_int(txt, tr("Valor da rolagem"), -32768, 32767)
                if v == 0:
                    raise ValueError(tr("O valor da rolagem não pode ser 0."))
                return {"delta": v}
            nums = re.findall(r"[-+]?\d+", txt)
            if len(nums) != 2:
                raise ValueError(tr("Digite Δx e Δy separados por espaço (ex.: 15 -4)."))
            return {"dx": int(nums[0]), "dy": int(nums[1])}

        def finish(save, go_next=False):
            if state["done"]:
                return
            state["done"] = True
            txt = e.get()
            e.destroy()
            if save:
                try:
                    changes = parse(txt)
                except ValueError as err:
                    changes = None
                    self._set_idle_status(tr("Valor não alterado: {err}", err=err))
                if changes and any(st.get(k) != v for k, v in changes.items()):
                    self._push_undo()
                    st.update(changes)
                    self._save_current()
                    if col == "#3":
                        self._refresh_times()
                    elif col == "#0":
                        self._update_rows(idx, block_pairs(m["steps"])[0].get(idx, idx))
                    else:
                        self._update_rows(idx, idx)
                    self._refresh_library()
            tree.focus_set()
            if go_next:
                rows = self._rows(tree)
                nxt = rows[rows.index(iid) + 1] if iid in rows and rows.index(iid) + 1 < len(rows) else ""
                if nxt:
                    tree.selection_set(nxt)
                    tree.focus(nxt)
                    if col == "#3" or self._cell_editable(nxt, col):
                        self._inline_edit(nxt, col)
                    return
            tree.selection_set(iid)
            tree.focus(iid)

        e.bind("<Return>", lambda ev: (finish(True), "break")[1])
        e.bind("<KP_Enter>", lambda ev: (finish(True), "break")[1])
        e.bind("<Tab>", lambda ev: (finish(True, go_next=True), "break")[1])
        e.bind("<Escape>", lambda ev: (finish(False), "break")[1])
        e.bind("<FocusOut>", lambda ev: finish(True))

    def _cell_editable(self, iid, col):
        st = self._cur()["steps"][int(iid)]
        if col in ("#5", "#6"):
            return st["type"] in MOUSE_TYPES
        return st["type"] in ("wheel", "goto", "for") or (st["type"] == "move" and "dx" in st)

    def _inline_edit_key(self, iid):
        """Duplo clique no Detalhe de uma tecla: aperte a nova tecla (Esc cancela)."""
        tree = self.steps_tree
        m = self._cur()
        e = self._inline_entry(iid, "#7")
        if e is None:
            return
        idx = int(iid)
        e.insert(0, tr("Aperte a nova tecla  (Esc cancela)"))
        e.state(["readonly"])
        state = {"done": False}
        self.hooks.paused += 1   # deixa F1–F12 e o atalho de gravar chegarem aqui

        def finish(vk=None):
            if state["done"]:
                return
            state["done"] = True
            self.hooks.paused -= 1
            e.destroy()
            tree.focus_set()
            tree.selection_set(iid)
            tree.focus(iid)
            if vk:
                self.set_step_key(idx, vk)

        def on_key(ev):
            if ev.keysym == "Escape":
                finish()
            else:
                vk = TK_KEYSYM_VK.get(ev.keysym, ev.keycode)
                if vk and 0 < vk < 255:
                    finish(vk)
            return "break"

        e.bind("<KeyPress>", on_key)
        e.bind("<FocusOut>", lambda ev: finish())

    def set_step_key(self, idx, vk):
        """Troca a tecla do passo idx e também do par apertar/soltar (e repetições) da mesma tecla."""
        m = self._cur()
        steps = m["steps"]
        st = steps[idx]
        old = st["vk"]
        if vk == old:
            return
        group = [idx]
        if st["type"] == "key_down":   # para a frente até o "soltar" dessa tecla
            for j in range(idx + 1, len(steps)):
                s = steps[j]
                if s["type"] in KEY_TYPES and s["vk"] == old:
                    group.append(j)
                    if s["type"] == "key_up":
                        break
        else:                          # "soltar": para trás até o "apertar" (inclui repetições)
            for j in range(idx - 1, -1, -1):
                s = steps[j]
                if s["type"] in KEY_TYPES and s["vk"] == old:
                    if s["type"] == "key_up":
                        break
                    group.append(j)
        self._push_undo()
        scan = user32.MapVirtualKeyW(vk, 0)
        for j in group:
            steps[j].update(vk=vk, scan=scan, ext=vk in EXT_VKS)
        self._save_current()
        self._update_rows(min(group), max(group))
        self._set_idle_status(tr("Tecla trocada para {v0} em {v1} passo(s)", v0=key_name(vk, scan, vk in EXT_VKS), v1=len(group))
                              + (tr(" (apertar e soltar).") if len(group) > 1 else "."))

    def _update_rows(self, lo, hi):
        """Atualiza só as linhas dos passos lo..hi (mais rápido que reconstruir a lista)."""
        m = self._cur()
        tree = self.steps_tree
        steps = m["steps"]
        pairs, _ = block_pairs(steps)
        gctx = step_group_ctx(steps, pairs)
        t = sum(s["wait"] for s in steps[:lo])
        for i in range(lo, hi + 1):
            st = steps[i]
            t += st["wait"]
            iid = str(i)
            if tree.exists(iid):
                vals, tag = self._step_view(i, st, t, self._inner_info(steps, i, pairs))
                if st["type"] == "end" and i in pairs:
                    vals = vals[:3] + (self._end_label(steps[pairs[i]]),) + vals[4:]
                tree.item(iid, text=self._group_text(st), values=vals, tags=self._row_tags(tag, gctx[i]))
        # o resumo "N passos escondidos" dos grupos fechados que contêm essas linhas
        for j, k in pairs.items():
            if j < lo <= k and steps[j]["type"] in BLOCK_TYPES and steps[j].get("collapsed") and j < lo:
                if tree.exists(str(j)):
                    tt = sum(s["wait"] for s in steps[:j + 1])
                    vals, tag = self._step_view(j, steps[j], tt, self._inner_info(steps, j, pairs))
                    tree.item(str(j), values=vals)

    def edit_step(self):
        m = self._cur()
        sel = self._sel_indices()
        if not m or not sel:
            return
        i = sel[0]
        old = m["steps"][i]
        if old["type"] == "end":
            self._set_idle_status(tr("Linha de fim do bloco: para editar o bloco, abra a linha de início dele."))
            return
        if old["type"] == "else":
            self._set_idle_status(tr("Linha Senão: não tem o que editar. Para tirar o Senão, apague a linha."))
            return
        res = StepDialog(self, old, n_steps=len(m["steps"]), var_names=macro_var_names(m["steps"])).show()
        if (res and old["type"] in ELSE_BLOCKS and res[0]["type"] not in ELSE_BLOCKS
                and i in else_map(m["steps"])):
            messagebox.showinfo(APP_NAME, tr("Este bloco tem um Senão, que só existe dentro de um Se ou Quando.\n"
                                "Apague a linha Senão antes de trocar o tipo do bloco."))
            return
        if res:
            self._push_undo()
            if old.get("collapsed") and res[0]["type"] in BLOCK_TYPES:
                res[0]["collapsed"] = True
            m["steps"][i] = res[0]
            self._save_current()
            self._rebuild_steps(select=[i])
            self._refresh_library()

    def insert_step(self):
        m = self._cur()
        if not m:
            return
        sel = self._sel_indices()
        idx = sel[-1] + 1 if sel else len(m["steps"])
        raw = [int(i) for i in self.steps_tree.selection() if i.isdigit()]
        if len(raw) == 1 and m["steps"][raw[0]]["type"] in BLOCK_TYPES and not m["steps"][raw[0]].get("collapsed"):
            idx = raw[0] + 1      # linha de início de um bloco aberto: o passo novo entra no começo dele
        ref = m["steps"][sel[-1]] if sel else None
        xy = (ref["x"], ref["y"]) if ref and "x" in ref else get_cursor_pos()
        blk = open_block_at(m["steps"], idx)
        allow_else = (blk is not None and m["steps"][blk]["type"] in ELSE_BLOCKS
                      and blk not in else_map(m["steps"]))
        dlg = StepDialog(self, None, insert=True, default_xy=xy, n_selected=len(sel), n_steps=len(m["steps"]),
                         allow_else=allow_else, var_names=macro_var_names(m["steps"]))
        res = dlg.show()
        if res and getattr(dlg, "wrap", False):   # bloco em volta dos passos selecionados
            if self._make_block(sel[0], sel[-1], res[0], select_name=False):
                self._set_idle_status(tr("{v0} criado em volta dos passos selecionados.", v0=BLOCK_NAMES[res[0]['type']]))
            return
        if res:
            self._push_undo()
            m["steps"][idx:idx] = res
            self._save_current()
            self._rebuild_steps(select=list(range(idx, idx + len(res))))
            self._refresh_library()

    def duplicate_steps(self):
        m = self._cur()
        sel = self._sel_indices()
        if not m or not sel:
            return
        self._push_undo()
        copies = strip_orphans([copy.deepcopy(m["steps"][i]) for i in sel])
        idx = sel[-1] + 1
        m["steps"][idx:idx] = copies
        self._save_current()
        self._rebuild_steps(select=list(range(idx, idx + len(copies))))
        self._refresh_library()

    def delete_steps(self):
        """Linha de início de bloco = apaga o bloco inteiro. Só a linha "fim" = desfaz o grupo
        (tira o início e o fim e mantém os passos de dentro)."""
        m = self._cur()
        sel = self._sel_indices()
        if not m or not sel:
            return
        steps = m["steps"]
        pairs, _ = block_pairs(steps)
        dels = set(sel)
        ungrouped = [pairs[i] for i in sel if steps[i]["type"] == "end" and i in pairs and pairs[i] not in dels]
        dels.update(ungrouped)
        elses = else_map(steps)
        dels.update(elses[i] for i in ungrouped if i in elses)   # Se desfeito: o Senão dele sai junto
        self._push_undo()
        for i in sorted(dels, reverse=True):
            del steps[i]
        self._save_current()
        nxt = min(min(dels), len(steps) - 1)
        self._rebuild_steps(select=[nxt] if nxt >= 0 else [])
        self._refresh_library()
        if ungrouped and len(dels) == 2 * len(ungrouped):
            self._set_idle_status(tr("Bloco desfeito: os passos de dentro continuam na macro."))

    # -- área de transferência de passos (vale entre macros enquanto o app está aberto)
    def copy_steps(self, verb="copiado(s)"):
        m = self._cur()
        sel = self._sel_indices()
        if not m or not sel:
            self._set_idle_status(tr("Selecione os passos que quer copiar."))
            return False
        self.step_clip = strip_orphans([copy.deepcopy(m["steps"][i]) for i in sel])
        self._set_idle_status(tr("{v0} passo(s) {verb}. Ctrl+V cola depois do passo selecionado (nesta ou em outra macro).", v0=len(self.step_clip), verb=tr(verb)))
        return True

    def cut_steps(self):
        if self.copy_steps("recortado(s)"):
            self.delete_steps()

    def paste_steps(self):
        m = self._cur()
        if not m:
            return
        if not self.step_clip:
            self._set_idle_status(tr("Nada para colar: copie passos antes (Ctrl+C)."))
            return
        sel = self._sel_indices()
        idx = sel[-1] + 1 if sel else len(m["steps"])
        new = copy.deepcopy(self.step_clip)
        self._push_undo()
        m["steps"][idx:idx] = new
        self._save_current()
        self._rebuild_steps(select=list(range(idx, idx + len(new))))
        self._refresh_library()
        self._set_idle_status(tr("{v0} passo(s) colado(s) em \"{v1}\".", v0=len(new), v1=m['name']))

    def move_steps(self, direction):
        """↑/↓: troca os passos selecionados com o vizinho visível. Bloco fechado (ou com a linha
        de início selecionada) anda inteiro; movimentos escondidos ficam onde estão."""
        m = self._cur()
        sel = self._sel_indices()
        if not m or not sel:
            return
        steps = m["steps"]
        selset = set(sel)
        pairs, _ = block_pairs(steps)
        show_moves = self.show_moves.get()
        tokens, i = [], 0      # (índices, visível?)
        while i < len(steps):
            st = steps[i]
            if st["type"] in BLOCK_TYPES and i in pairs and (st.get("collapsed") or i in selset):
                tokens.append((list(range(i, pairs[i] + 1)), True))
                i = pairs[i] + 1
                continue
            tokens.append(([i], show_moves or st["type"] != "move"))
            i += 1
        vis = [k for k, (_, v) in enumerate(tokens) if v]
        order = vis[:]
        is_sel = lambda k: all(x in selset for x in tokens[k][0])
        rng = range(len(order)) if direction < 0 else range(len(order) - 1, -1, -1)
        moved = False
        for k in rng:
            if is_sel(order[k]):
                j = k + direction
                if 0 <= j < len(order) and not is_sel(order[j]):
                    order[k], order[j] = order[j], order[k]
                    moved = True
        if not moved:
            return False
        new_tokens = tokens[:]
        for slot, src in zip(vis, order):
            new_tokens[slot] = tokens[src]
        new_idx = [x for idxs, _ in new_tokens for x in idxs]
        new = [steps[x] for x in new_idx]
        if block_pairs(new)[1]:
            self._set_idle_status(tr("Não dá para mover assim: o fim de um bloco não vai para antes do início, "
                                  "e o Senão não sai de dentro do Se dele."))
            return False
        # ↑/↓ seguidos (ou segurando o botão) contam como uma alteração só no Desfazer
        now = time.monotonic()
        burst = self._move_burst
        if not (burst and burst[0] == self.current_id and now - burst[1] < 1.0):
            self._push_undo()
        self._move_burst = (self.current_id, now)
        m["steps"] = new
        self._save_current()
        new_sel = [p for p, x in enumerate(new_idx) if x in selset]
        changed = [p for p, x in enumerate(new_idx) if p != x]
        tree = self.steps_tree
        has_blocks = any(s["type"] in BLOCK_TYPES or s["type"] in ("end", "else") for s in new)
        if has_blocks:
            self._rebuild_steps(select=new_sel)
        else:
            self._update_rows(min(changed), max(changed))
            tree.selection_set([str(i) for i in new_sel])
        visible = set(self._rows(tree))
        lead_pool = [str(i) for i in new_sel if str(i) in visible]
        if lead_pool:
            lead = lead_pool[0] if direction < 0 else lead_pool[-1]
            tree.focus(lead)
            tree.see(lead)
        return True

    def _hold_start(self, direction):
        """Segurar ↑/↓: move uma vez e, depois de 0,4 s, continua movendo rápido até soltar."""
        self._hold_stop()

        def rep():
            self._hold_job = self.root.after(60, rep) if self.move_steps(direction) else None

        if self.move_steps(direction):
            self._hold_job = self.root.after(400, rep)

    def _hold_stop(self):
        if self._hold_job:
            self.root.after_cancel(self._hold_job)
            self._hold_job = None

    # -- grupos e blocos (Se / Enquanto / Repetir)
    def _block_range(self, lo, hi):
        """Ajusta lo..hi para não cortar blocos ao meio. None se não der (o trecho começa dentro
        de um bloco e termina fora dele, ou vice-versa)."""
        steps = self._cur()["steps"]
        pairs, _ = block_pairs(steps)
        changed = True
        while changed:
            changed = False
            for i in range(lo, hi + 1):
                if steps[i]["type"] in BLOCK_TYPES and i in pairs and pairs[i] > hi:
                    hi, changed = pairs[i], True
        if block_pairs(steps[lo:hi + 1])[1]:
            return None
        return lo, hi

    def _make_block(self, lo, hi, start, select_name=True):
        """Põe os passos lo..hi dentro de um bloco novo (start = passo de início). True se criou."""
        m = self._cur()
        rng = self._block_range(lo, hi)
        if rng is None:
            self._set_idle_status(tr("Não dá para agrupar assim: o trecho começa dentro de um bloco e termina "
                                  "fora dele. Escolha passos do mesmo nível."))
            return False
        lo, hi = rng
        self._push_undo()
        m["steps"][hi + 1:hi + 1] = [{"wait": 0, "type": "end"}]
        m["steps"][lo:lo] = [start]
        self._save_current()
        self._rebuild_steps(select=[lo])
        self.steps_tree.focus(str(lo))
        self._refresh_library()
        if select_name:
            self._inline_edit(str(lo), "#0")
        return True

    def group_steps(self):
        """Ctrl+G / Agrupar: os passos selecionados viram um grupo (do primeiro ao último)."""
        m = self._cur()
        sel = self._sel_indices()
        if not m or not sel:
            self._set_idle_status(tr("Agrupar: selecione os passos (ou dê duplo clique na coluna Grupo(s) "
                                  "do primeiro e depois do último passo)."))
            return
        if self._make_block(sel[0], sel[-1], {"wait": 0, "type": "group", "name": ""}):
            self._set_idle_status(tr("Grupo criado. Digite o nome e Enter (Esc mantém \"Grupo\")."))

    def ungroup_steps(self):
        """Ctrl+Shift+G / Desagrupar: tira o bloco selecionado (ou o que contém o passo selecionado),
        mantendo os passos de dentro."""
        m = self._cur()
        tree = self.steps_tree
        if not m:
            return
        steps = m["steps"]
        pairs, _ = block_pairs(steps)
        raw = sorted(int(i) for i in tree.selection())
        if not raw and tree.focus().isdigit():
            raw = [int(tree.focus())]
        start = next((i for i in raw if steps[i]["type"] in BLOCK_TYPES and i in pairs), None)
        if start is None and raw:
            r = raw[0]
            if steps[r]["type"] == "end" and r in pairs:
                start = pairs[r]
            else:  # bloco mais interno que contém o passo
                inside = [j for j, k in pairs.items() if steps[j]["type"] in BLOCK_TYPES and j < r < k]
                start = max(inside) if inside else None
        if start is None:
            self._set_idle_status(tr("Desagrupar: selecione um grupo/bloco ou um passo dentro dele."))
            return
        end = pairs[start]
        kind = BLOCK_NAMES[steps[start]["type"]]
        els = else_map(steps).get(start)
        self._push_undo()
        del steps[end]
        if els is not None:      # Se desfeito: o Senão dele sai junto (os passos ficam)
            del steps[els]
        del steps[start]
        self._save_current()
        self._rebuild_steps(select=[start] if start < len(steps) else [])
        self._refresh_library()
        self._set_idle_status(tr("{kind} desfeito: os passos de dentro continuam na macro.", kind=kind))

    def _group_column_double(self, row, st):
        """Duplo clique na coluna Grupo(s): no 1º passo marca o início; no 2º cria o grupo.
        Na linha de um bloco: renomeia."""
        m = self._cur()
        pick = getattr(self, "_group_pick", None)
        if pick and pick[0] == self.current_id:
            a = next((i for i, s in enumerate(m["steps"]) if s is pick[1]), None)
            self._cancel_group_pick(quiet=True)
            if a is None:
                return
            b = int(row)
            pairs, _ = block_pairs(m["steps"])
            hi = max(a, b)
            if m["steps"][hi]["type"] in BLOCK_TYPES and hi in pairs:
                hi = pairs[hi]
            if self._make_block(min(a, b), hi, {"wait": 0, "type": "group", "name": ""}):
                self._set_idle_status(tr("Grupo criado. Digite o nome e Enter (Esc mantém \"Grupo\")."))
            return
        if st["type"] in BLOCK_TYPES:
            self._inline_edit(row, "#0")
            return
        self._group_pick = (self.current_id, st)
        tags = tuple(self.steps_tree.item(row, "tags")) + ("pick",)
        self.steps_tree.tag_configure("pick", background=PAL["pick"])
        self.steps_tree.item(row, tags=tags)
        self._set_idle_status(tr("Início do grupo no passo #{v0}. Agora dê duplo clique na coluna Grupo(s) do ÚLTIMO passo do grupo (Esc cancela).", v0=int(row) + 1))

    def _cancel_group_pick(self, quiet=False):
        pick = getattr(self, "_group_pick", None)
        self._group_pick = None
        if not pick:
            return None
        tree = self.steps_tree
        m = self._cur()
        if m and pick[0] == self.current_id:
            for i, s in enumerate(m["steps"]):
                if s is pick[1] and tree.exists(str(i)):
                    tree.item(str(i), tags=tuple(t for t in tree.item(str(i), "tags") if t != "pick"))
        if not quiet:
            self._set_idle_status(tr("Marcação de grupo cancelada."))
        return "break"

    def edit_condition(self, i):
        """Abre a janela da condição (imagem, texto ou variável) do Se/Enquanto/Quando da linha i."""
        m = self._cur()
        st = m["steps"][i]
        res = open_cond_dialog(self, st["cond"], var_names=macro_var_names(m["steps"]))
        if res is not None and res != st["cond"]:
            self._push_undo()
            st["cond"] = res
            self._save_current()
            self._update_rows(i, i)
            self._set_idle_status(tr("Condição salva: {v0}.", v0=cond_summary(res)))

    def merge_moves(self):
        """Ctrl+M: junta movimentos seguidos num só (soma Δx/Δy e as esperas; termina na última posição)."""
        m = self._cur()
        sel = self._sel_indices()
        if not m:
            return
        if len(sel) < 2:
            self._set_idle_status(tr("Mesclar: selecione 2 ou mais movimentos seguidos do mouse."))
            return
        steps = m["steps"]
        if any(steps[i]["type"] != "move" for i in sel):
            self._set_idle_status(tr("Mesclar: só funciona com movimentos do mouse (há outro tipo de passo na seleção)."))
            return
        if sel[-1] - sel[0] != len(sel) - 1:
            self._set_idle_status(tr("Mesclar: os movimentos precisam estar seguidos, sem nenhum passo no meio."))
            return
        group = [steps[i] for i in sel]
        if len({bool(s.get("cam")) for s in group}) > 1:
            self._set_idle_status(tr("Mesclar: a seleção mistura movimentos de câmera e de cursor; selecione só um tipo."))
            return
        last = group[-1]
        merged = {"wait": sum(s["wait"] for s in group), "type": "move", "x": last["x"], "y": last["y"]}
        if any("dx" in s for s in group):
            merged["dx"] = sum(s.get("dx", 0) for s in group)
            merged["dy"] = sum(s.get("dy", 0) for s in group)
        if last.get("cam"):
            merged["cam"] = True
        self._push_undo()
        steps[sel[0]:sel[-1] + 1] = [merged]
        self._save_current()
        self._rebuild_steps(select=[sel[0]])
        self._refresh_library()
        det = f" (Δx {merged['dx']:+d}, Δy {merged['dy']:+d})" if "dx" in merged else ""
        self._set_idle_status(tr("{v0} movimentos mesclados em 1{det}. Ctrl+Z desfaz.", v0=len(group), det=det))

    def adjust_waits(self):
        m = self._cur()
        if not m or not m["steps"]:
            return
        sel = self._sel_indices()
        res = AdjustDialog(self, len(sel)).show()
        if not res:
            return
        op, v, scope, include_moves = res
        idxs = sel if scope == "sel" else range(len(m["steps"]))
        idxs = [i for i in idxs if include_moves or m["steps"][i]["type"] != "move"]
        if not idxs:
            return
        self._push_undo()
        for i in idxs:
            w = m["steps"][i]["wait"]
            if op == "set":
                w = v
            elif op == "pct":
                w = int(round(w * v / 100.0))
            else:
                w = w + v
            m["steps"][i]["wait"] = max(0, w)
        self._save_current()
        self._refresh_times()
        self._refresh_library()
        self._set_idle_status(tr("Esperas ajustadas em {v0} passo(s).", v0=len(idxs)))

    def _on_ctrl_z(self, ev):
        if isinstance(ev.widget, (tk.Entry, ttk.Entry, ttk.Spinbox, ttk.Combobox)):
            return None
        self.undo_last()
        return "break"

    def _on_ctrl_y(self, ev):
        if isinstance(ev.widget, (tk.Entry, ttk.Entry, ttk.Spinbox, ttk.Combobox)):
            return None
        self.redo_last()
        return "break"

    def _swap_history(self, src, dst, empty_msg, done_msg):
        mid = self.current_id
        stack = src.get(mid)
        if not mid or not stack:
            self._set_idle_status(empty_msg)
            return
        self._commit_fields()
        stack = src.get(mid)  # _commit_fields pode ter gravado uma mudança pendente
        if not stack:
            self._set_idle_status(empty_msg)
            return
        dst.setdefault(mid, []).append(copy.deepcopy(self.lib.macros[mid]))
        del dst[mid][:-50]
        self.lib.macros[mid] = stack.pop()
        self._move_burst = None
        self._save_current()
        sel = self._sel_indices()
        self._load_editor(mid)
        n = len(self.lib.macros[mid]["steps"])
        keep = [i for i in sel if i < n]
        if keep:
            self._rebuild_steps(select=keep)
        self._refresh_library()
        self._set_idle_status(done_msg)

    def undo_last(self):
        self._swap_history(self.undo, self.redo, tr("Nada para desfazer."), tr("Alteração desfeita. Ctrl+Y refaz."))

    def redo_last(self):
        self._swap_history(self.redo, self.undo, tr("Nada para refazer."), tr("Alteração refeita."))

    # ------------------------------------------------------------- outros
    def show_options(self):
        res = OptionsDialog(self).show()
        if res:
            lang_changed = res.get("lang") != self.cfg.get("lang")
            theme_changed = (res.get("theme") != self.cfg.get("theme", "auto")
                             or res.get("colorblind") != self.cfg.get("colorblind", False))
            self.cfg.update(res)
            save_config(self.cfg)
            self.hooks.hotkeys = self.cfg["hotkeys"]
            self._update_hotkey_texts()
            self._set_idle_status(tr("Opções salvas."))
            if lang_changed:
                # nas duas línguas: quem acabou de trocar talvez não leia a antiga
                if messagebox.askyesno(APP_NAME, "Restart now to change the language?\n"
                                       "Reiniciar agora para trocar o idioma?"):
                    self.restart()
                else:
                    self._set_idle_status("The new language applies next time the app opens. / "
                                          "O idioma novo vale na próxima vez que o app abrir.")
            elif theme_changed:
                if messagebox.askyesno(APP_NAME, tr("Reiniciar agora para aplicar as cores novas?")):
                    self.restart()
                else:
                    self._set_idle_status(tr("O tema novo vale na próxima vez que o app abrir."))

    def restart(self):
        """Fecha e abre o app de novo (para trocar o idioma de todas as janelas)."""
        if self.hooks.mode != "idle":
            messagebox.showinfo(APP_NAME, tr("Termine a gravação ou a reprodução antes."))
            return
        self.on_close(force=True)
        if _mutex:
            kernel32.CloseHandle(_mutex)
        if getattr(sys, "frozen", False):
            cmd = [sys.executable] + sys.argv[1:]
        else:
            cmd = [sys.executable, "-I", os.path.abspath(__file__)] + sys.argv[1:]
        try:
            subprocess.Popen(cmd, close_fds=True)
        except Exception:
            log_exception("reiniciar")

    def timer_hotkey(self, kind):
        """Ctrl+Alt+T (simples): abre e começa; de novo encerra; de novo mede outra vez.
        Ctrl+Alt+Y (programado): abre a configuração; de novo começa; contando, cancela."""
        w = self.timers.get(kind)
        if w is None or not w.winfo_exists():
            w = self.timers[kind] = TimerWindow(self, kind)
            if kind == "timer":
                w.start()
            else:
                w.open_config()
            return
        w.hotkey()

    def show_vars(self):
        """Janela Variáveis: o valor de cada variável da macro, ao vivo durante a reprodução."""
        w = getattr(self, "vars_win", None)
        if w is not None and w.winfo_exists():
            w.deiconify()
            w.lift()
            w.refresh()
            return
        self.vars_win = VarsWindow(self)

    def show_tutorial(self):
        """Janela Tutorial (conteúdo do docs\\tutorial.html). Já aberta: traz para a frente.
        Sem o arquivo ou com erro: mostra a ajuda curta."""
        w = getattr(self, "tutorial_win", None)
        if w is not None and w.winfo_exists():
            w.deiconify()
            w.lift()
            w.focus_force()
            return
        self.tutorial_win = None
        try:
            data = parse_tutorial()
        except (OSError, ValueError):
            log_exception("ler tutorial")
            self.show_help()
            return
        try:
            tut_set_palette(PAL.get("dark"))
            self.tutorial_win = TutorialWindow(self, data)
        except Exception:
            log_exception("abrir tutorial")
            for c in self.root.winfo_children():
                if isinstance(c, TutorialWindow):
                    c.destroy()
            self.show_help()

    def show_help(self):
        messagebox.showinfo(tr("{APP_NAME} {APP_VERSION} — Ajuda", APP_NAME=APP_NAME, APP_VERSION=APP_VERSION), tr(HELP_TEXT).format(
            rec=self.hk_name("record"), save=self.hk_name("save"), discard=self.hk_name("discard"),
            stop=self.hk_name("stop")))

    def on_close(self, force=False):
        # janela de diálogo aberta (ex.: Comparar imagem dentro do Editar passo): fecha uma por uma antes
        try:
            cur = self.root.grab_current()
        except (tk.TclError, KeyError):
            cur = None
        if isinstance(cur, Modal) and cur.winfo_exists():
            cur.cancel()
            self.root.after(80, lambda: self.on_close(force))
            return
        if not force and self.hooks.mode == "recording":
            if not messagebox.askyesno(APP_NAME, tr("Há uma gravação em andamento. Fechar e descartar?")):
                return
        self.hooks.end_recording()
        for w in list(self.timers.values()):
            try:
                w.close()
            except tk.TclError:
                pass
        if self.player:
            self.player.stop_event.set()
            self.player.join(2)
        self._commit_fields()
        self.hooks.stop()
        OCR.close()
        geo = self.root.geometry()
        if self.root.state() == "normal" and geometry_on_screen(geo):   # minimizado fica em -32000: não guarda
            self.cfg["geometry"] = geo
        save_config(self.cfg)
        self.root.destroy()

    # ------------------------------------------------- autoteste (prints)
    def _selftest_logic(self):
        res = []

        def ok(name, cond):
            res.append(("OK   " if cond else "FAIL ") + name)

        mid = self.current_id
        m = self._cur()
        tree = self.steps_tree
        n0 = len(m["steps"])
        # edição direta da espera
        iid = next(k for k in tree.get_children() if m["steps"][int(k)]["type"] == "mouse_down")
        i = int(iid)
        self._inline_edit_wait(iid)
        ent = [w for w in tree.winfo_children() if isinstance(w, ttk.Entry)][0]
        ent.focus_force()
        self.root.update()
        ent.delete(0, "end")
        ent.insert(0, "5000")
        ent.event_generate("<Return>")
        self.root.update()
        with open(self.lib.path(mid), encoding="utf-8") as f:
            on_disk = json.load(f)
        ok("espera editada direto na tabela e salva no arquivo",
           m["steps"][i]["wait"] == 5000 and on_disk["steps"][i]["wait"] == 5000 and str(tree.set(iid, "wait")) == "5000")
        # Tab passa para a próxima linha
        self._inline_edit_wait(iid)
        ent = [w for w in tree.winfo_children() if isinstance(w, ttk.Entry)][0]
        ent.focus_force()
        self.root.update()
        ent.delete(0, "end")
        ent.insert(0, "4000")
        ent.event_generate("<Tab>")
        self.root.update()
        ent2 = [w for w in tree.winfo_children() if isinstance(w, ttk.Entry) and w.winfo_exists()]
        ok("Tab confirma e abre a próxima espera", m["steps"][i]["wait"] == 4000 and len(ent2) == 1)
        if ent2:
            ent2[0].event_generate("<Escape>")
            self.root.update()
        self.undo_last()
        self.undo_last()
        m = self._cur()
        ok("desfazer volta o valor original", m["steps"][i]["wait"] != 5000 and m["steps"][i]["wait"] != 4000)
        # mover passo para cima
        tree.selection_set(str(i))
        before = copy.deepcopy(m["steps"])
        self.move_steps(-1)
        m = self._cur()
        ok("↑ troca a ordem", m["steps"][i - 1] == before[i] and m["steps"][i] == before[i - 1])
        self.undo_last()
        # excluir e desfazer
        m = self._cur()
        tree.selection_set(str(i))
        self.delete_steps()
        ok("excluir passo", len(self._cur()["steps"]) == n0 - 1)
        self.undo_last()
        ok("desfazer exclusão", len(self._cur()["steps"]) == n0)
        # duplicar passos
        tree.selection_set(str(i))
        self.duplicate_steps()
        ok("duplicar passo", len(self._cur()["steps"]) == n0 + 1)
        self.undo_last()
        # campos
        self.repeat_var.set("7")
        self._commit_fields()
        ok("campo Executar salvo", self._cur()["repeat"] == 7)
        self.repeat_var.set("abc")
        self._commit_fields()
        ok("valor inválido volta ao anterior", self.repeat_var.get() == "7")
        self.undo_last()
        # atalho
        self.slot_var.set("F2")
        self._on_slot_combo()
        ok("trocar atalho para F2", self.slots.get(2) == mid and self._slot_of(mid) == 2
           and 0x71 in self.hooks.slots_assigned and 0x70 not in self.hooks.slots_assigned)
        # ocultar movimentos + mover pulando ocultos
        self.show_moves.set(False)
        self._rebuild_steps()
        vis = [int(k) for k in tree.get_children()]
        ok("ocultar movimentos", all(self._cur()["steps"][k]["type"] != "move" for k in vis))
        self.show_moves.set(True)
        self._rebuild_steps()
        return res

    def _selftest(self):
        out = self.selftest_dir
        os.makedirs(out, exist_ok=True)

        def rect(name, w):
            w.update_idletasks()
            w.update()
            with open(os.path.join(out, name + ".rect"), "w") as f:
                f.write(f"{w.winfo_rootx()} {w.winfo_rooty()} {w.winfo_width()} {w.winfo_height()}")

        def dialog(name, d):
            self.root.after(900, lambda: rect(name, d))
            self.root.after(2000, d.cancel)
            d.show()

        report = [f"hooks_ok={self.hooks.error is None and self.hooks.ready.is_set()}",
                  f"macros={len(self.lib.macros)}"]
        try:
            report += self._selftest_logic()
        except Exception:
            report.append("LOGIC_EXCEPTION " + traceback.format_exc())
        rect("1_principal", self.root)
        time.sleep(1.2)
        m = self._cur()
        if m and m["steps"]:
            kids = self.steps_tree.get_children()
            pick = next((k for k in kids if m["steps"][int(k)]["type"] == "mouse_down"), kids[0])
            self.steps_tree.selection_set(pick)
            dialog("2_editar_passo", StepDialog(self, m["steps"][int(pick)]))
            dialog("3_inserir_passo", StepDialog(self, None, insert=True, default_xy=(100, 200)))
            dialog("4_ajustar_esperas", AdjustDialog(self, 1))
        dialog("5_opcoes", OptionsDialog(self))
        self.show_moves.set(False)
        self._toggle_moves()
        rect("6_sem_movimentos", self.root)
        time.sleep(1.2)
        self.show_moves.set(True)
        self._toggle_moves()
        with open(os.path.join(out, "selftest_ok.txt"), "w", encoding="utf-8") as f:
            f.write("\n".join(report))
        self.on_close(force=True)


_mutex = None
WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
user32.EnumWindows.argtypes = [WNDENUMPROC, wintypes.LPARAM]
user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.IsIconic.argtypes = [wintypes.HWND]
user32.ShowWindow.argtypes = [wintypes.HWND, ctypes.c_int]
user32.SetForegroundWindow.argtypes = [wintypes.HWND]


def find_app_window():
    """Janela principal de outra cópia aberta do app (título = nome do app, com ou sem prefixo
    como "● GRAVANDO — "). Acha também janela escondida. None se não achar."""
    found = []
    cls, title = ctypes.create_unicode_buffer(64), ctypes.create_unicode_buffer(512)

    @WNDENUMPROC
    def cb(hwnd, _lp):
        user32.GetClassNameW(hwnd, cls, 64)
        if cls.value == "TkTopLevel":
            user32.GetWindowTextW(hwnd, title, 512)
            t = title.value
            if t == APP_NAME or t.endswith(" " + APP_NAME):
                found.append(hwnd)
                return False
        return True

    user32.EnumWindows(cb, 0)
    return found[0] if found else None


def bring_existing_window():
    """Mostra e traz para a frente a janela da cópia que já está aberta. True se achou."""
    hwnd = find_app_window()
    if not hwnd:
        return False
    user32.ShowWindow(hwnd, 9 if user32.IsIconic(hwnd) else 5)   # SW_RESTORE / SW_SHOW
    user32.SetForegroundWindow(hwnd)
    return True


def ddocr_check(out_path):
    """Grava num arquivo (JSON) o que o DDOCR encontrou: pastas, numpy, Tesseract e uma leitura de teste."""
    rep = {"frozen": bool(getattr(sys, "frozen", False)), "base_dir": BASE_DIR, "ocr_dir": OCR_DIR,
           "profiles_dir": PROFILES_DIR}
    try:
        base, langs = ddocr_status()
        rep.update(base=base, langs=sorted(langs), dll=find_tesseract_dll())
        try:
            import numpy
            rep["numpy"] = numpy.__version__ + " @ " + os.path.dirname(numpy.__file__)
        except ImportError as e:
            rep["numpy"] = "ERRO: " + str(e)
        w, h = 120, 40
        got = OCR.read(w, h, b"\xff" * (w * h * 4))        # imagem branca: lê "" se o motor funciona
        rep.update(read=got, error=OCR.error, ok=got is not None)
    except Exception:
        rep.update(ok=False, exception=traceback.format_exc())
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(rep, f, ensure_ascii=False, indent=1)


def main():
    global _mutex
    args = sys.argv[1:]
    selftest_dir = None
    if "--data" in args:
        set_data_dir(args[args.index("--data") + 1])
    if "--selftest" in args:
        selftest_dir = args[args.index("--selftest") + 1]
    migrate_old_names(DATA_ROOT)
    set_language(load_config()["lang"])
    if "--ddocr-check" in args:          # diagnóstico sem janela: o DDOCR carrega neste PC?
        ddocr_check(args[args.index("--ddocr-check") + 1])
        return
    set_dpi_awareness()
    try:     # barra de tarefas: agrupa como DDMRecorder (com o ícone dele), não como "Python"
        ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID(APP_ID)
    except (AttributeError, OSError):
        pass
    _mutex =kernel32.CreateMutexW(None, False, "Local\\DDMRecorder_" + re.sub(r"\W", "_", CONFIG_PATH)[-180:])
    if ctypes.get_last_error() == 183:  # ERROR_ALREADY_EXISTS
        if bring_existing_window():
            return
        r = tk.Tk()
        r.withdraw()
        messagebox.showinfo(APP_NAME, tr(
            "O {app} já está aberto, mas não achei a janela dele.\n\nAbra o Gerenciador de Tarefas (Ctrl+Shift+Esc), "
            "aba Detalhes, finalize o pythonw.exe e abra o {app} de novo.", app=APP_NAME))
        r.destroy()
        return
    root = tk.Tk()
    guard_minimize(root)
    try:
        App(root, selftest_dir)
        root.mainloop()
    except Exception:
        log_exception("inicialização")
        messagebox.showerror(APP_NAME, tr("Erro ao iniciar. Detalhes em txt\\errors.log."))
        raise


if __name__ == "__main__":
    main()
