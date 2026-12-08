// Mockup saja (bukan kode produksi): sprite ikon garis dan pemilih layar lewat hash URL (#masuk, #antrean, #detail,
// #mutasi). Ikon digambar ulang sederhana dengan gaya garis mockup korporat arah A (stroke 1.75, ujung bulat).
const SPRITE = `
<svg xmlns="http://www.w3.org/2000/svg" style="display:none">
  <symbol id="i-home" viewBox="0 0 24 24"><path d="M3 10.5 12 3l9 7.5"/><path d="M5 9.5V20h14V9.5"/><path d="M10 20v-6h4v6"/></symbol>
  <symbol id="i-id" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="9" cy="11" r="2.2"/><path d="M5.8 16.2c.6-1.6 1.8-2.4 3.2-2.4s2.6.8 3.2 2.4"/><path d="M14.5 10h4M14.5 13.5h3"/></symbol>
  <symbol id="i-gedung" viewBox="0 0 24 24"><path d="M4 21V5l8-2v18"/><path d="M12 8h8v13"/><path d="M7.5 8h1M7.5 12h1M7.5 16h1M15.5 12h1M15.5 16h1"/><path d="M2.5 21h19"/></symbol>
  <symbol id="i-kunci" viewBox="0 0 24 24"><circle cx="8" cy="14" r="4"/><path d="m11 11 9-9M17 5l2 2M15 7l2 2"/></symbol>
  <symbol id="i-invoice" viewBox="0 0 24 24"><path d="M6 3h9l4 4v14H6z"/><path d="M15 3v4h4"/><path d="M9 12h7M9 16h5"/></symbol>
  <symbol id="i-bank" viewBox="0 0 24 24"><path d="M3 9.5 12 4l9 5.5"/><path d="M5 10v8M9.5 10v8M14.5 10v8M19 10v8"/><path d="M3 20.5h18"/></symbol>
  <symbol id="i-setuju" viewBox="0 0 24 24"><path d="M9 11.5 11 13.5l4-4"/><path d="M12 3 5 6v5c0 4.5 3 8.3 7 10 4-1.7 7-5.5 7-10V6z"/></symbol>
  <symbol id="i-menu" viewBox="0 0 24 24"><path d="M4 7h16M4 12h16M4 17h16"/></symbol>
  <symbol id="i-keluar" viewBox="0 0 24 24"><path d="M14 4h5v16h-5"/><path d="M10 8 6 12l4 4"/><path d="M6 12h10"/></symbol>
  <symbol id="i-cari" viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="m16 16 4.5 4.5"/></symbol>
  <symbol id="i-kanan" viewBox="0 0 24 24"><path d="m9 6 6 6-6 6"/></symbol>
  <symbol id="i-kiri" viewBox="0 0 24 24"><path d="m15 6-6 6 6 6"/></symbol>
  <symbol id="i-perisai" viewBox="0 0 24 24"><path d="M12 3 5 6v5c0 4.5 3 8.3 7 10 4-1.7 7-5.5 7-10V6z"/></symbol>
  <symbol id="i-jam" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/></symbol>
  <symbol id="i-surat" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2"/><path d="m4 7 8 6 8-6"/></symbol>
  <symbol id="i-gembok" viewBox="0 0 24 24"><rect x="5" y="10.5" width="14" height="10" rx="2"/><path d="M8 10.5V7.5a4 4 0 0 1 8 0v3"/></symbol>
  <symbol id="i-tambah" viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></symbol>
  <symbol id="i-saring" viewBox="0 0 24 24"><path d="M4 6h16M7 12h10M10 18h4"/></symbol>
  <symbol id="i-x" viewBox="0 0 24 24"><path d="M6 6l12 12M18 6 6 18"/></symbol>
  <symbol id="i-gambar" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="9" cy="10" r="1.6"/><path d="m4 18 5.5-5 4 3.5L16 14l4 4"/></symbol>
  <symbol id="logo" viewBox="0 0 64 64"><path fill="#087F78" stroke="none" d="M32 6C29.8 6 27.7 6.7 26 8L13.5 17.5C11.3 19.2 10 21.8 10 24.6V48C10 51.3 12.7 54 16 54H33.5C30.2 51.5 28.5 47.4 29 43H20V26.2C20 24.6 20.8 23.1 22.1 22.1L29.6 16.4C31 15.3 33 15.3 34.4 16.4L41.9 22.1C43.2 23.1 44 24.6 44 26.2V31.5C47.7 28.6 51.4 26.8 54 26.2V24.6C54 21.8 52.7 19.2 50.5 17.5L38 8C36.3 6.7 34.2 6 32 6Z"/><path fill="#2AA188" stroke="none" d="M55.5 28.5C44.5 29 35.5 36.2 33.8 46.8C33.3 49.8 33.7 52.5 34.6 54.5C38.5 54.8 43.2 53.7 47.3 50.6C53.2 46.1 56.2 38.2 55.5 28.5Z"/><path fill="none" d="M35.2 53.5C38.8 46.8 44.2 41.2 51.2 36.2" stroke="#FFFFFF" stroke-width="2.4" stroke-linecap="round"/></symbol>
  <symbol id="i-zoom" viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="m16 16 4.5 4.5M11 8.5v5M8.5 11h5"/></symbol>
  <symbol id="i-putar" viewBox="0 0 24 24"><path d="M20 11a8 8 0 1 0-2.3 5.7"/><path d="M20 5v6h-6"/></symbol>
  <symbol id="i-penuh" viewBox="0 0 24 24"><path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/></symbol>
  <symbol id="i-segar" viewBox="0 0 24 24"><path d="M4 12a8 8 0 0 1 13.7-5.7L20 8.5"/><path d="M20 4v4.5h-4.5"/><path d="M20 12a8 8 0 0 1-13.7 5.7L4 15.5"/><path d="M4 20v-4.5h4.5"/></symbol>
  <symbol id="i-kilat" viewBox="0 0 24 24"><path d="M13 3 5 13.5h6L10 21l8-10.5h-6z"/></symbol>
  <symbol id="i-panah" viewBox="0 0 24 24"><path d="M5 12h14M13 6l6 6-6 6"/></symbol>
  <symbol id="i-keluhan" viewBox="0 0 24 24"><path d="M4 5h16v11H9l-5 4z"/><path d="M8 9.5h8M8 12.5h5"/></symbol>
  <symbol id="i-lapis" viewBox="0 0 24 24"><path d="m12 3 9 5-9 5-9-5z"/><path d="m3 13 9 5 9-5"/></symbol>
  <symbol id="i-hp"viewBox="0 0 24 24"><rect x="7" y="2.5" width="10" height="19" rx="2"/><path d="M11 18.5h2"/></symbol>
</svg>`;
document.body.insertAdjacentHTML("afterbegin", SPRITE);

function tampil() {
  const id = (location.hash || "#masuk").slice(1);
  for (const s of document.querySelectorAll(".screen")) s.classList.toggle("on", s.id === id);
}
window.addEventListener("hashchange", tampil);
tampil();
