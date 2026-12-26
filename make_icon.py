# Icone : trois tubes lumineux sur fond graphite.
import struct, zlib
N=256; W=[(62,(255,79,60),70),(128,(255,176,46),36),(194,(0,194,168),88)]
def rr(x,y,x0,y0,x1,y1,r):
    dx=max(x0+r-x,0,x-(x1-r)); dy=max(y0+r-y,0,y-(y1-r)); return max(0,min(1,r-(dx*dx+dy*dy)**.5+.5))
raw=bytearray()
for y in range(N):
    raw.append(0)
    for x in range(N):
        c=[20,25,26]; a=rr(x,y,4,4,252,252,56)
        for cx,col,top in W:
            m=rr(x,y,cx-17,top,cx+17,216,17); core=rr(x,y,cx-5,top+14,cx+5,202,5)*.55
            c=[c[i]+(col[i]-c[i])*m for i in range(3)]; c=[v+(255-v)*core for v in c]
        raw+=bytes([*(int(v) for v in c),int(a*255)])
ch=lambda t,d: struct.pack('>I',len(d))+t+d+struct.pack('>I',zlib.crc32(t+d))
png=b'\x89PNG\r\n\x1a\n'+ch(b'IHDR',struct.pack('>IIBBBBB',N,N,8,6,0,0,0))+ch(b'IDAT',zlib.compress(bytes(raw),9))+ch(b'IEND',b'')
open('icons/icon.png','wb').write(png)
open('icons/icon.ico','wb').write(struct.pack('<HHH',0,1,1)+struct.pack('<BBBBHHII',0,0,0,0,1,32,len(png),22)+png)
