# Third-party notices

JShot uses the Rust standard library, the Microsoft Windows Rust bindings, the TOML settings libraries and the ONNX Runtime bindings listed below. These components are available under the MIT license (also offered under Apache-2.0 upstream). Build-only dependencies are listed in Cargo.lock and are not shipped as application libraries.

- Rust standard library: Copyright (c) 2010 The Rust Project Developers. Source and licenses: https://github.com/rust-lang/rust
- windows 0.58.0, windows-core 0.58.0, windows-result 0.2.0, windows-strings 0.1.0, windows-targets 0.52.6, windows_x86_64_msvc 0.52.6: Copyright (c) Microsoft Corporation. Source and licenses: https://github.com/microsoft/windows-rs

- toml 1.1.8, toml_datetime 1.1.2, toml_parser 1.1.5, toml_writer 1.1.3, serde_spanned 1.1.2: Copyright (c) Individual contributors. Source and licenses: https://github.com/toml-rs/toml
- serde_core 1.0.229: Source and licenses: https://github.com/serde-rs/serde
- ort 2.0.0-rc.15, ort-sys 2.0.0-rc.15 (Rust bindings that load ONNX Runtime from a DLL fetched on demand), ndarray 0.17.2, matrixmultiply 0.3.11, rawpointer 0.2.1, num-complex 0.4.6, num-integer 0.1.47, num-traits 0.2.19, autocfg 1.5.1, portable-atomic 1.15.0, portable-atomic-util 0.2.8, pin-project-lite 0.2.19, smallvec 1.16.6, tracing 0.1.44, tracing-core 0.1.37: Copyright (c) their respective authors. Sources and licenses: https://crates.io/crates/ort and the repositories linked from each crate page. These are available under the MIT license (most are also offered under Apache-2.0).
- libloading 0.9.1: Copyright (c) 2015 Simonas Kazlauskas, ISC license (text below). Source: https://github.com/nagisa/rust_libloading

Optional files that JShot downloads only when the user chooses to, and does not distribute: ONNX Runtime (MIT license, Copyright (c) Microsoft Corporation, https://github.com/microsoft/onnxruntime) and the PP-OCRv6 text detection and recognition models (Apache-2.0 license, PaddlePaddle Authors, https://github.com/PaddlePaddle/PaddleOCR; ONNX files curated by RapidOCR, https://github.com/RapidAI/RapidOCR).

The following MIT license applies to these components under their respective copyright notices above:

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Winnow

winnow 1.0.4. Source and license: https://github.com/winnow-rs/winnow

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## libloading

libloading 0.9.1. Source and license: https://github.com/nagisa/rust_libloading

Copyright © 2015, Simonas Kazlauskas

Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby granted, provided that the above copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

## rqrr (QR code reading) and its dependencies

rqrr 0.11.0: Copyright 2019 Moritz Wanzenböck, MIT OR Apache-2.0, and a port of quirc (below). lru 0.18.5: Copyright (c) 2016 Jerome Froelich, MIT. hashbrown 0.17.2 and g2p, g2gen, g2poly 1.2.2: MIT OR Apache-2.0, Copyright (c) 2018 Moritz Wanzenböck and others. foldhash 0.2.0: Zlib license (below). The MIT license text above applies to the MIT-licensed components.

quirc, in rqrr:

quirc -- QR-code recognition library
Copyright (C) 2010-2012 Daniel Beer <dlbeer@gmail.com>

ISC License
===========

Permission to use, copy, modify, and/or distribute this software for
any purpose with or without fee is hereby granted, provided that the
above copyright notice and this permission notice appear in all
copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL
WARRANTIES WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE
AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL
DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR
PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER
TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
PERFORMANCE OF THIS SOFTWARE.

foldhash 0.2.0:

Copyright (c) 2024 Orson Peters

This software is provided 'as-is', without any express or implied warranty. In
no event will the authors be held liable for any damages arising from the use of
this software.

Permission is granted to anyone to use this software for any purpose, including
commercial applications, and to alter it and redistribute it freely, subject to
the following restrictions:

1. The origin of this software must not be misrepresented; you must not claim
    that you wrote the original software. If you use this software in a product,
    an acknowledgment in the product documentation would be appreciated but is
    not required.

2. Altered source versions must be plainly marked as such, and must not be
    misrepresented as being the original software.

3. This notice may not be removed or altered from any source distribution.

## Ideas adapted from other projects

- Koma (https://github.com/Kutius/koma), MIT License, Copyright (c) 2026 Kutius. The tolerant long-screenshot alignment in `src/softmatch.rs` (sticky band and active-column detection, coarse-to-fine mean-difference search seeded with the previous shift, runner-up check) and the automatic-scrolling rules (stop after a run of unchanged frames, slow down on failures, yield to the user's mouse) follow Koma's design and were written from scratch in Rust. The MIT license text of the original is available in its repository.

