<#-- Ikon garis sebaris tema ruang-sehat-admin (CR-055 paket 2). Bentuk sama dengan sprite rancangan
     docs/design/backoffice-2026-12/bersama.js (gambar ulang proyek, garis 1.75, ujung bulat; bukan pustaka pihak ketiga)
     dan ikon web/backoffice. Warna mengikuti currentColor; selalu dekoratif (aria-hidden). -->
<#macro garis name size=16>
<#local d = {
  "perisai": '<path d="M12 3 5 6v5c0 4.5 3 8.3 7 10 4-1.7 7-5.5 7-10V6z"/>',
  "gembok": '<rect x="5" y="10.5" width="14" height="10" rx="2"/><path d="M8 10.5V7.5a4 4 0 0 1 8 0v3"/>',
  "surat": '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="m4 7 8 6 8-6"/>',
  "panah": '<path d="M5 12h14M13 6l6 6-6 6"/>',
  "centang": '<path d="m5 12.5 4.5 4.5L19 7.5"/>'
}>
<svg class="rs-bo-ikon" xmlns="http://www.w3.org/2000/svg" width="${size?c}" height="${size?c}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">${d[name]?no_esc}</svg>
</#macro>
