# Test programs

GLSL programs for `tests/passes.rs`, compiled ahead because the tests don't
need a GLSL compiler. After a change, with glslang:

```sh
for f in composite.frag quad.vert spread.comp; do glslangValidator -V "$f" -o "$f.spv"; done
```
