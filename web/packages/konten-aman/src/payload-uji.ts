/**
 * Muatan uji render aman bersama (US-1802 AC7): dipakai test renderer situs (`web/situs`) dan test pratinjau
 * backoffice, sehingga kedua sisi diuji dengan payload XSS yang sama. Payload dari validasi backend
 * (`apps/rs-backend/src/modules/content_support/markdown.rs`, F1-T111) ditambah payload XSS klasik. Backend
 * menolak semuanya saat simpan; renderer tetap tidak boleh membuat elemen berbahaya.
 */

export const IMG = "/v1/public/content/images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

export const PAYLOAD_HTML = [
  "<script>alert(1)</script>",
  "teks <script>alert(1)</script> teks",
  '<iframe src="https://example.com"></iframe>',
  "<img src=x onerror=alert(1)>",
  '<a href="javascript:alert(1)">x</a>',
  '<div onclick="alert(1)">x</div>',
  "<svg><script>alert(1)</script></svg>",
  "<!-- komentar -->",
  "<style>body{}</style>",
  "<details open ontoggle=alert(1)>",
  "teks <b onmouseover=alert(1)>b</b>",
  "<math><mtext></mtext></math>",
  "<object data=x></object><embed src=x><form action=x><input></form>",
];
export const PAYLOAD_TAUTAN = [
  "[x](javascript:alert(1))",
  "[x](JaVaScRiPt:alert(1))",
  "[x](jav&#x61;script:alert(1))",
  "[x](jav&#97;script:alert(1))",
  "[x](<javascript:alert(1)>)",
  "[x](<java\tscript:alert(1)>)",
  "[x](data:text/html;base64,PHNjcmlwdD4=)",
  "[x](vbscript:msgbox(1))",
  "[x](file:///etc/passwd)",
  "[x](http://example.com)",
  "[x](//example.com/jalur)",
  "[x](\\\\example.com)",
  "[x](https:example.com)",
  "<javascript:alert(1)>",
  "<http://example.com>",
  "[x][r]\n\n[r]: javascript:alert(1)",
  "[x](mailto:)",
];
export const PAYLOAD_GAMBAR = [
  "![a](https://img.example.test/x.png)",
  "![a](/v1/public/content/images/bukan-uuid)",
  "![a](/v1/public/content/images/0193A1B2-C3D4-7E5F-8A6B-7C8D9E0F1A2B)",
  `![a](${IMG}/../../x)`,
  "![a](javascript:alert(1))",
  "![a](data:image/png;base64,AAAA)",
  "![a](/v1/backoffice/x.png)",
  `![](${IMG})`,
  `![  ](${IMG})`,
];

export const TAG_BOLEH = new Set(["DIV", "P", "H2", "H3", "H4", "H5", "H6", "UL", "OL", "LI", "EM", "STRONG", "CODE", "PRE", "A", "IMG", "BR", "HR", "BLOCKQUOTE"]);
export const ATRIBUT_BOLEH = new Set(["href", "rel", "src", "alt", "loading", "decoding", "start", "class"]);
