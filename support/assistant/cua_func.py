import json,os,socket,sys,subprocess,time
from datetime import datetime
import base64, io
from hid_keyboard import HIDKeyboardHelper


SNAPSHOT_SOCKET = '/run/kvm/vin_snapshot.sock'
# The NanoKVM server starts this program with a socket as file 3 and hands the reports to the PC:
# 8 bytes keyboard, 4 bytes relative mouse, 6 bytes absolute mouse
hid_socket = socket.socket(fileno=3)
hid_helper = HIDKeyboardHelper()


def send_tp_hid(x,y, w,h):
    print("--> move to %d,%d"%(int(x*w),int(y*h)))
    x = int(x*0x7fff)
    y = int(y*0x7fff)
    hid_socket.send(bytes([0, x%256, x//256, y%256, y//256, 0]))

# [buttons, x_movement, y_movement, wheel_movement]
def send_mouse_hid_full(btn, dx, dy, wheel):
    hid_socket.send(bytes([btn, dx&0xff, dy&0xff, wheel]))

def send_mouse_hid(btn, wheel):
    hid_socket.send(bytes([btn, 0, 0, wheel]))


def send_keyboard_hid(hid):
    hid_socket.send(bytes(hid))

def encode_image(path):
    with open(path, "rb") as f:
        return base64.b64encode(f.read()).decode("utf-8")

def mouse(x, y, btn, w,h):
    # move mouse
    if x!=0 or y!=0:
        send_tp_hid(x, y, w,h)
        time.sleep(0.1)
    # btn action
    if btn == 1 or btn == 2:
        val = btn  #0x01 left, 0x02 right
        send_mouse_hid(btn, 0)
        time.sleep(0.05)
        send_mouse_hid(0, 0)
        time.sleep(0.5)
    elif btn == 3 or btn ==4:
        val = btn-2  #left/right double
        send_mouse_hid(val, 0)
        time.sleep(0.05)
        send_mouse_hid(0, 0)
        time.sleep(0.1) 
        send_mouse_hid(val, 0)
        time.sleep(0.05)
        send_mouse_hid(0, 0)
    elif btn == 5 :
        #scroll down 
        send_mouse_hid(0, 0xfe)
        send_mouse_hid(0, 0xfe)
        send_mouse_hid(0, 0xfe)
        send_mouse_hid(0, 0xfe)
        time.sleep(0.1)
        send_mouse_hid(0, 0)
    elif btn == 6:
        #scroll up 
        send_mouse_hid(0, 0x02)
        send_mouse_hid(0, 0x02)
        send_mouse_hid(0, 0x02)
        send_mouse_hid(0, 0x02)
        time.sleep(0.1)
        send_mouse_hid(0, 0)
    else:
        return -1
    return 0

def drag(x0, y0, x1, y1, w, h):
    # move mouse
    send_tp_hid(x0, y0, w,h)
    time.sleep(0.1)
    # press left btn
    send_mouse_hid(1, 0)
    time.sleep(0.1)
    # move mouse
    dx_rest = int((x1-x0)*w)
    dy_rest = int((y1-y0)*h)
    while dx_rest!=0 or dy_rest!=0:
        dd = 16
        dx = max(-dd, min(dd, dx_rest))
        dy = max(-dd, min(dd, dy_rest))
        x0 = x0+dx
        y0 = y0+dy
        #print("move %d,%d to %d,%d, target %d,%d"%(dx,dy,x0,y0,x1,y1))
        send_mouse_hid_full(1, dx, dy, 0)
        time.sleep(0.01)
        dx_rest -= dx
        dy_rest -= dy
    # release left btn
    send_mouse_hid(0, 0)
    return 0


'''
key_desc is str like this
'a','A','F11','CTRL+C','CTRL+SHIFT+A','ALT+F4','GUI+L'

special key str define like this:
'F1','F2','F3','F4','F5','F6','F7','F8','F9','F10','F11','F12',
'ENTER','ESCAPE','BACKSPACE','TAB','SPACE','CAPS_LOCK',
'RIGHT_ARROW','LEFT_ARROW','DOWN_ARROW','UP_ARROW',
'LEFT_CONTROL','LEFT_SHIFT','LEFT_ALT','LEFT_GUI','RIGHT_CONTROL',
'RIGHT_SHIFT','RIGHT_ALT','RIGHT_GUI',
'''
def keyboard(key_desc):
    sequence = hid_helper.generate_hid_sequence(key_desc)
    if isinstance(sequence, str):  #error str
        return -1, sequence
    else:
        for i, report in enumerate(sequence):
            send_keyboard_hid(report)
            time.sleep(0.02)
        return 0, "OK"


def typestr(content):
    lower_chars = "`1234567890-=qwertyuiop[]\\asdfghjkl;'zxcvbnm,./"
    upper_chars = "~!@#$%^&*()_+QWERTYUIOP{}|ASDFGHJKL:\"ZXCVBNM<>?"
    desc_chars =  "`1234567890-=QWERTYUIOP[]\\ASDFGHJKL;'ZXCVBNM,./"
    print("Type in: ", end="")
    err = 0
    info = "OK"
    for c in content:
        desc_char = ''
        if c in lower_chars:
            desc_char = desc_chars[lower_chars.index(c)]
        elif c in upper_chars:
            desc_char = desc_chars[upper_chars.index(c)]
            desc_char = "SHIFT+" + desc_char
        elif c == ' ': #space
            desc_char = 'SPACE'
        elif c == 0x08: # Backspace
            desc_char = 'BACKSPACE'
        elif c == 0x09: # Tab
            desc_char = 'TAB'
        elif c == 0x0d: # Enter
            desc_char = 'ENTER'
        if desc_char != '':
            print("%s "%desc_char, end="")
            err,info = keyboard(desc_char)
            if err!=0:
                break
        else:
            err = -1
            info = "Unsupported char '%s'"%c
            break
    return err, info

def backspace(n):
    for i in range(n):
        err,info = keyboard('BACKSPACE')
        time.sleep(0.02)
    return 0, "OK"

def sleep(sec):
    time.sleep(sec)
    return 0

if 0:
    from maix import image, nn, app
    model = "/root/models/pp_ocr.mud"
    ocr = nn.PP_OCR(model)

def snapshot():
    """A fresh JPEG of the screen from the video program."""
    request = {"version": 1, "cmd": "capture_fresh", "quality": 80, "timeout_ms": 3000,
               "x": 0, "y": 0, "w": 0, "h": 0}
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(4)
        s.connect(SNAPSHOT_SOCKET)
        s.sendall(json.dumps(request).encode() + b"\n")
        with s.makefile("rb") as f:
            reply = json.loads(f.readline())
            if not reply["ok"]:
                raise OSError(reply["message"])
            jpeg = f.read(reply["size"])
            if len(jpeg) < reply["size"]:
                raise OSError("incomplete picture")
            return jpeg

def capture_screen(prefix):
    try:
        return base64.b64encode(snapshot()).decode(), None
    except (OSError, ValueError, KeyError) as e:
        print(f"Error fetching frame: {e}")
        return None, None


def capture_screen_pikvm(prefix):
    if prefix == None:
        prefix = "/tmp/cua_"
    now = datetime.now()
    timestamp = now.strftime("%Y%m%d_%H%M%S")
    filename = prefix + f"{timestamp}.jpg"
    cmd = ["curl","-k","-u", "admin:admin",
        "https://localhost/api/streamer/snapshot?save=1&preview_quality=95",
        "--output", filename]
    subprocess.run(cmd, check=True)
    img = encode_image(filename)
    return img, filename

