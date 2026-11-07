import SlicerVerify

def main : IO Unit :=
  do
    IO.println "Slicer verification specs loaded"
    IO.println "Centre-line tolerance: 0.41 mm (0.2 numerical + 0.21 half-bead)"
    IO.println "Outer wall width: 0.42 mm"
    IO.println "Ring 0 inset: 0.21 mm (half bead width)"
