// Pemeriksaan otomatis verifikasi WhatsApp mode reverse (login-rs-wa-kirim.ftl, ADR-037, CR-062). Tidak berbuat apa pun
// di halaman lain. Mengirim formulir #kc-rs-wa-kirim-form (tanpa tombol, jadi provider membaca sebagai pemeriksaan
// status) tiap 5 detik selama halaman terlihat dan tantangan belum lewat umur (data-rs-wa-periksa = sisa detik).
// Tidak membaca atau menyimpan kode: kode hanya ada di href tautan wa.me dan tidak disentuh skrip ini.
(function () {
  "use strict";
  var SELANG_MS = 5000;
  var form = document.getElementById("kc-rs-wa-kirim-form");
  if (!form) {
    return;
  }
  var sisa = parseInt(form.getAttribute("data-rs-wa-periksa") || "", 10);
  if (!(sisa > 0)) {
    return;
  }
  var batas = Date.now() + sisa * 1000;
  var terkirim = false;
  function sedangMengisiSimulator() {
    var aktif = document.activeElement;
    var sim = document.getElementById("kc-rs-wa-simulator");
    return !!(sim && aktif && sim.contains(aktif));
  }
  function periksa() {
    if (terkirim || Date.now() >= batas) {
      return;
    }
    if (document.visibilityState !== "visible" || sedangMengisiSimulator()) {
      window.setTimeout(periksa, SELANG_MS);
      return;
    }
    terkirim = true;
    form.submit();
  }
  document.addEventListener("visibilitychange", function () {
    // Kembali dari WhatsApp: periksa segera, tanpa menunggu selang berikutnya.
    if (document.visibilityState === "visible" && !terkirim && !sedangMengisiSimulator()) {
      window.setTimeout(periksa, 500);
    }
  });
  window.setTimeout(periksa, SELANG_MS);
})();
