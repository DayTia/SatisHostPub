"""Capture only the installer's own HWND; run the native isolated install button smoke test."""
import argparse, ctypes as C, ctypes.wintypes as W, hashlib, lzma, os, struct, subprocess, sys, tempfile, time
from pathlib import Path
from PIL import Image, ImageDraw
u=C.windll.user32; g=C.windll.gdi32; k=C.windll.kernel32
u.SetProcessDpiAwarenessContext(C.c_void_p(-4))
for f in [u.GetDC,g.CreateCompatibleDC,g.CreateCompatibleBitmap,g.SelectObject,u.GetDlgItem]:f.restype=W.HANDLE
u.GetDC.argtypes=[W.HWND];u.ReleaseDC.argtypes=[W.HWND,W.HDC];u.GetDlgItem.argtypes=[W.HWND,C.c_int]
g.CreateCompatibleDC.argtypes=[W.HDC];g.CreateCompatibleBitmap.argtypes=[W.HDC,C.c_int,C.c_int];g.SelectObject.argtypes=[W.HDC,W.HANDLE];g.DeleteDC.argtypes=[W.HDC];g.DeleteObject.argtypes=[W.HANDLE]
u.PrintWindow.argtypes=[W.HWND,W.HDC,W.UINT];u.GetWindowRect.argtypes=[W.HWND,C.POINTER(W.RECT)]
u.SendMessageW.argtypes=[W.HWND,W.UINT,W.WPARAM,W.LPARAM];u.GetWindowThreadProcessId.argtypes=[W.HWND,C.POINTER(W.DWORD)]
u.IsWindowVisible.argtypes=[W.HWND];u.IsWindowEnabled.argtypes=[W.HWND]
u.SetWindowPos.argtypes=[W.HWND,W.HWND,C.c_int,C.c_int,C.c_int,C.c_int,W.UINT]
u.LoadImageW.argtypes=[W.HINSTANCE,C.c_void_p,W.UINT,C.c_int,C.c_int,W.UINT];u.LoadImageW.restype=W.HANDLE
u.DrawIconEx.argtypes=[W.HDC,C.c_int,C.c_int,W.HANDLE,C.c_int,C.c_int,W.UINT,W.HANDLE,W.UINT]
u.DestroyIcon.argtypes=[W.HANDLE];u.FillRect.argtypes=[W.HDC,C.POINTER(W.RECT),W.HANDLE]
k.LoadLibraryExW.argtypes=[W.LPCWSTR,W.HANDLE,W.DWORD];k.LoadLibraryExW.restype=W.HANDLE
k.FreeLibrary.argtypes=[W.HANDLE]
g.CreateSolidBrush.argtypes=[W.DWORD];g.CreateSolidBrush.restype=W.HANDLE
def app_window(pid):
    found=[]
    @C.WINFUNCTYPE(W.BOOL,W.HWND,W.LPARAM)
    def cb(w,_):
        n=W.DWORD();u.GetWindowThreadProcessId(w,C.byref(n)); txt=C.create_unicode_buffer(100);u.GetClassNameW(w,txt,100)
        if n.value==pid and txt.value=="SatisHostNativeInstaller1":found.append(w)
        return True
    u.EnumWindows(cb,0)
    return found[0] if found else None
def wait_for(check,secs=20):
    start=time.monotonic()
    while time.monotonic()-start<secs:
        res=check()
        if res:return res
        time.sleep(.1)
    raise RuntimeError("Timed out waiting for native setup")
def text(w):
    buf=C.create_unicode_buffer(32768);u.SendMessageW(W.HWND(w),0x000D,len(buf),C.addressof(buf));return buf.value
def bitmap_image(dc,b,width,height):
    class Header(C.Structure):
        _fields_=[("size",W.DWORD),("width",W.LONG),("height",W.LONG),("planes",W.WORD),("bits",W.WORD),("compression",W.DWORD),("size_image",W.DWORD),("x",W.LONG),("y",W.LONG),("used",W.DWORD),("important",W.DWORD)]
    hdr=Header(C.sizeof(Header),width,-height,1,32,0,0,0,0,0,0);bits=C.create_string_buffer(width*height*4)
    g.GetDIBits.argtypes=[W.HDC,W.HANDLE,W.UINT,W.UINT,C.c_void_p,C.c_void_p,W.UINT]
    if g.GetDIBits(dc,b,0,height,bits,C.byref(hdr),0)!=height:raise RuntimeError("Readback failed")
    return Image.frombytes("RGB",(width,height),bits.raw,"raw","BGRX")

def capture(w,path):
    rect=W.RECT();u.GetWindowRect(w,C.byref(rect));width,height=rect.right-rect.left,rect.bottom-rect.top
    dc=u.GetDC(w);m=g.CreateCompatibleDC(dc);b=g.CreateCompatibleBitmap(dc,width,height);old=g.SelectObject(m,b)
    try:
        if not u.PrintWindow(w,m,2):raise RuntimeError("PrintWindow failed")
        g.SelectObject(m,old)
        im=bitmap_image(m,b,width,height);im.save(path)
        assert len(im.resize((200,140)).getcolors(50000))>120,"Unexpected blank screenshot"
    finally:
        g.SelectObject(m,old);g.DeleteObject(b);g.DeleteDC(m);u.ReleaseDC(w,dc)

def native_icon(exe, side):
    """Read the exact PE's primary resource without executing its code."""
    mod=k.LoadLibraryExW(str(exe),None,0x22) # DATAFILE | IMAGE_RESOURCE
    if not mod:raise RuntimeError(f"Cannot read PE resources: {exe}")
    icon=u.LoadImageW(mod,101,1,side,side,0)
    dc=u.GetDC(None);mem=g.CreateCompatibleDC(dc);b=g.CreateCompatibleBitmap(dc,side,side);old=g.SelectObject(mem,b)
    brush=g.CreateSolidBrush(0x171717)
    try:
        if not icon or not u.FillRect(mem,C.byref(W.RECT(0,0,side,side)),brush):
            raise RuntimeError(f"Missing primary icon resource in {exe}")
        if not u.DrawIconEx(mem,0,0,icon,side,side,0,None,3):
            raise RuntimeError(f"Cannot render primary icon from {exe}")
        g.SelectObject(mem,old)
        image=bitmap_image(mem,b,side,side)
        assert len(image.getcolors(side*side+1)) > 8, f"Blank icon in {exe}"
        return image
    finally:
        g.SelectObject(mem,old);g.DeleteObject(b);g.DeleteDC(mem);u.ReleaseDC(None,dc);g.DeleteObject(brush)
        if icon:u.DestroyIcon(icon)
        k.FreeLibrary(mod)

def verify_program_icons(exe,out):
    package=exe.read_bytes()
    if package[-104:-88]!=b"SatisHostSetupV2":
        return # Legacy input has only a single setup/removal PE.
    _, compressed, raw, remove_len, hub_sha, remove_sha=struct.unpack("<16sQQQ32s32s",package[-104:])
    split=len(package)-104-compressed
    remove=package[split-remove_len:split]
    hub=lzma.decompress(package[split:-104])
    assert len(hub)==raw and hashlib.sha256(hub).digest()==hub_sha
    assert len(remove)==remove_len and hashlib.sha256(remove).digest()==remove_sha
    with tempfile.TemporaryDirectory(prefix="satishost-icon-qa-") as scratch:
        root=Path(scratch)
        hub_exe=root/"SatisHost.exe";hub_exe.write_bytes(hub)
        remove_exe=root/"Uninstall SatisHost.exe";remove_exe.write_bytes(remove)
        canvas=Image.new("RGB",(420,156),"#171717");draw=ImageDraw.Draw(canvas)
        large=[]
        for i,(name,path) in enumerate([("SatisHost",hub_exe),("Installer",exe),("Uninstaller",remove_exe)]):
            x=i*140
            big=native_icon(path,72);large.append(big.tobytes());canvas.paste(big,(x+34,12))
            canvas.paste(native_icon(path,32),(x+39,94));canvas.paste(native_icon(path,16),(x+85,102))
            draw.text((x+35,136),name,fill="#ecece5")
        assert len(set(large))==3,"The primary PE icons must all be distinct"
        canvas.save(out/"setup-program-icons.png")
def check_bounds(w):
    """Use real child HWND rectangles: keep the footer clear of the bottom edge."""
    rect=W.RECT();u.GetWindowRect(w,C.byref(rect))
    for identifier in range(100,112):
        child=u.GetDlgItem(w,identifier)
        assert child,"Missing control "+str(identifier)
        if not u.IsWindowVisible(child):continue
        box=W.RECT();u.GetWindowRect(child,C.byref(box))
        assert rect.left<=box.left<box.right<=rect.right and rect.top<=box.top<box.bottom<=rect.bottom, f"Clipped control {identifier}"
        if identifier==100:assert rect.bottom-box.bottom>=6,"Footer lacks clearance"

def run(exe,out):
    out.mkdir(parents=True,exist_ok=True)
    verify_program_icons(exe,out)
    for mode in ["welcome","install","remove","purge","server-success","server-failure"]:
        # All actions including the welcome preview use a fresh temp layout; never the real registry.
        args=[str(exe),"--qa-remove-ui" if mode in {"remove","purge"} else "--qa-ui"]
        if mode=="purge":args.append("--qa-purge-fixture")
        if mode=="remove":args.append("--qa-progress-fixture")
        if mode.startswith("server-"):args.extend(["--qa-server-fixture",mode])
        p=subprocess.Popen(args,creationflags=subprocess.CREATE_NO_WINDOW)
        w=None
        try:
            w=wait_for(lambda:app_window(p.pid));time.sleep(.5)
            primary=u.GetDlgItem(w,100)
            child=lambda ix:u.GetDlgItem(w,ix)
            click=lambda ix:u.SendMessageW(child(ix),0x00F5,0,0)
            check_bounds(w)
            if mode=="welcome":
                capture(w,out/"setup-welcome.png")
                # Full, independent shortcut choices. Server implies SteamCMD only while selected.
                assert text(child(102))=="Desktop shortcut: on" and text(child(105))=="Start menu shortcut: on"
                click(105);assert text(child(105))=="Start menu shortcut: off" and text(child(102))=="Desktop shortcut: on"
                click(102);assert text(child(102))=="Desktop shortcut: off"
                click(103);assert text(child(103))=="SteamCMD: on"
                click(103);assert text(child(103))=="SteamCMD: off"
                click(106);assert text(child(106))=="Dedicated server: on" and text(child(103))=="SteamCMD: required"
                assert not u.IsWindowEnabled(child(103))
                time.sleep(.3);capture(w,out/"setup-optional-server.png")
                click(106);assert text(child(103))=="SteamCMD: off" and u.IsWindowEnabled(child(103))
                click(103);time.sleep(.3);capture(w,out/"setup-optional-steamcmd.png")
                # Scale both axes, matching the fixed-aspect layout used on compact work areas.
                u.SetWindowPos(w,None,0,0,576,429,0x0002|0x0004|0x0010)
                time.sleep(.3);check_bounds(w);capture(w,out/"setup-compact.png")
            elif mode=="purge":
                # Never confirm deletion from the UI fixture. Check visibility, exact paths,
                # that a forced command is inert before acknowledgment, and cancellation.
                assert text(child(110))=="Full cleanup: erase both SatisHost folders: off"
                assert u.IsWindowEnabled(child(110)) and not u.IsWindowEnabled(child(107))
                assert text(primary)=="Remove SatisHost"
                capture(w,out/"setup-remove-full-choice.png")
                click(110);assert text(primary)=="Review removal"
                click(100);assert text(primary)=="Permanently delete folders"
                assert not u.IsWindowEnabled(primary) and u.IsWindowVisible(child(111))
                paths=text(child(108)).splitlines()
                assert len(paths)==2 and all(Path(x).is_absolute() for x in paths), paths
                assert str(Path(paths[1]).parent.name)=="Simulated LocalAppData", paths
                assert all(Path(x).is_dir() for x in paths), paths
                snapshot=[{x.name for x in Path(folder).iterdir()} for folder in paths]
                assert all(snapshot)
                u.SendMessageW(w,0x0111,100,0)
                assert text(primary)=="Permanently delete folders"
                assert [{x.name for x in Path(folder).iterdir()} for folder in paths]==snapshot
                check_bounds(w);capture(w,out/"setup-remove-full-review.png")
                # Verify the two-action footer on a compact display as well.
                u.SetWindowPos(w,None,0,0,576,459,0x0002|0x0004|0x0010)
                time.sleep(.25);check_bounds(w);capture(w,out/"setup-remove-full-review-compact.png")
                assert text(primary)=="Permanently delete folders" and not u.IsWindowEnabled(primary)
                click(111);assert u.IsWindowEnabled(primary)
                time.sleep(.22);capture(w,out/"setup-remove-full-review-acknowledged.png")
                click(109);assert text(primary)=="Review removal"
                assert [{x.name for x in Path(folder).iterdir()} for folder in paths]==snapshot
                click(100);assert not u.IsWindowEnabled(primary) # Back clears the acknowledgment
                click(109);click(110)
                assert text(primary)=="Remove SatisHost" and text(child(110)).endswith(": off")
            elif mode.startswith("server-"):
                click(106);click(100)
                wait_for(lambda:text(primary)=="Downloading server files: 37%",15)
                check_bounds(w);capture(w,out/"setup-server-progress.png")
                wait_for(lambda:text(primary)=="Verifying server files",10)
                check_bounds(w);capture(w,out/"setup-server-verifying.png")
                if mode=="server-failure":
                    wait_for(lambda:text(primary)=="Open installed SatisHost",15)
                    capture(w,out/"setup-server-failure.png")
                else:
                    wait_for(lambda:text(primary)=="Open SatisHost",15)
                    capture(w,out/"setup-server-complete.png")
            else:
                assert text(primary)==("Remove SatisHost" if mode=="remove" else "Install SatisHost")
                if mode=="remove":
                    assert u.IsWindowVisible(child(107)) and text(child(107)).endswith(": off")
                    assert u.IsWindowVisible(child(110)) and text(child(110)).endswith(": off") and not u.IsWindowEnabled(child(110))
                    capture(w,out/"setup-remove.png")
                click(100)
                if mode=="remove":
                    wait_for(lambda:text(primary)=="Working...",10)
                    check_bounds(w);capture(w,out/"setup-removing.png")
                wait_for(lambda:text(primary)==("Close setup" if mode=="remove" else "Open SatisHost"),40)
                time.sleep(.2);check_bounds(w)
                capture(w,out/("setup-removed.png" if mode=="remove" else "setup-complete.png"))
        finally:
            if w:u.PostMessageW(w,0x0010,0,0)
            try:p.wait(5)
            except subprocess.TimeoutExpired:
                p.terminate();p.wait(5);raise RuntimeError("Native installer failed to close cleanly")
if __name__=="__main__":
    parser=argparse.ArgumentParser();parser.add_argument("setup",type=Path);parser.add_argument("out",type=Path);args=parser.parse_args()
    run(args.setup.resolve(),args.out.resolve())
