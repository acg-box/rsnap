"""Read WindowServer geometry without capturing any window content."""
import ctypes as C
from ctypes.util import find_library
import plistlib

cf = C.CDLL(find_library("CoreFoundation"))
cg = C.CDLL(find_library("CoreGraphics"))
ptr = C.c_void_p


def function(library, name, result, *args):
    call = getattr(library, name)
    call.restype = result
    call.argtypes = args
    return call


windows = function(cg, "CGWindowListCopyWindowInfo", ptr, C.c_uint32, C.c_uint32)
encode = function(cf, "CFPropertyListCreateData", ptr, ptr, ptr, C.c_long, C.c_ulong, ptr)
length = function(cf, "CFDataGetLength", C.c_long, ptr)
contents = function(cf, "CFDataGetBytePtr", ptr, ptr)
release = function(cf, "CFRelease", None, ptr)


def visible_windows():
    rows = windows(17, 0)
    try:
        data = encode(None, rows, 200, 0, None)
        try:
            return plistlib.loads(C.string_at(contents(data), length(data)))
        finally:
            release(data)
    finally:
        release(rows)
