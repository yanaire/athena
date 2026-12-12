"""Generate a binary STL cuboid in millimetres from three validated dimensions."""
import struct
import sys

x, y, z = map(float, sys.argv[1:])
vertices = (
    (0, 0, 0), (x, 0, 0), (x, y, 0), (0, y, 0),
    (0, 0, z), (x, 0, z), (x, y, z), (0, y, z),
)
faces = (
    ((0, 0, -1), 0, 3, 2, 1), ((0, 0, 1), 4, 5, 6, 7),
    ((0, -1, 0), 0, 1, 5, 4), ((0, 1, 0), 2, 3, 7, 6),
    ((-1, 0, 0), 3, 0, 4, 7), ((1, 0, 0), 1, 2, 6, 5),
)
out = sys.stdout.buffer
out.write(struct.pack("<80sI", b"Athena rectangular solid (mm)", 12))
for normal, a, b, c, d in faces:
    for i, j, k in ((a, b, c), (a, c, d)):
        out.write(struct.pack("<12fH", *normal, *vertices[i], *vertices[j], *vertices[k], 0))
