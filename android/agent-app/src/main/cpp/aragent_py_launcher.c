// Minimal argv launcher for the bundled CPython runtime.
//
// The PEP 738 package ships libpython3.14.so, not an executable. This PIE is
// packaged as libaragent_py.so so `eval py` can spawn it like any other
// interpreter; -Wl,-rpath,$ORIGIN lets Bionic find libpython and its sibling
// dependencies in the same native-library directory. The host sets PYTHONHOME
// so the interpreter finds the extracted stdlib (python314.zip).
extern int Py_BytesMain(int argc, char **argv);

int main(int argc, char **argv) {
	return Py_BytesMain(argc, argv);
}
