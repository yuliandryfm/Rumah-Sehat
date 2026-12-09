// Isian kode autentikator (TOTP) berkotak per digit, tema ruang-sehat-admin (CR-055 paket 2, arah 4 hijau). Turunan
// js/rsKodeKotak.js tema ruang-sehat-korporat (pola KEPUTUSAN-1582); bedanya hanya alfabet: kode TOTP realm `admin`
// berisi angka saja (otpPolicyDigits 6), jadi selain 0-9 dibuang. Peningkatan progresif atas SATU isian sungguhan `otp`:
// nama, nilai yang dikirim, dan batas panjangnya tidak berubah, jadi tanpa skrip ini halaman tetap memakai isian biasa.
// Skrip hanya menambah kelas rs-kode--aktif (isian menjadi lapisan transparan di atas kotak dekoratif aria-hidden) dan
// menyalin nilai isian ke kotak. Tempel, isi otomatis `autocomplete="one-time-code"`, backspace, dan pembaca layar tetap
// bekerja pada isian itu. Disajikan dari origin Keycloak lewat theme.properties (bukan skrip sebaris). Tanpa dependensi.
(function () {
  "use strict";

  // Kode TOTP hanya angka (kebijakan OTP realm admin); spasi, tanda hubung, dan karakter lain dibuang.
  function bersihkan(teks) {
    return String(teks || "").replace(/[^0-9]/g, "");
  }

  function pasang(wadah) {
    var isian = wadah.querySelector("input.rs-kode__isian");
    var sel = wadah.querySelectorAll(".rs-kode__sel");
    var maks = sel.length;
    // Gagal-aman: bila jumlah kotak tidak sama dengan batas isian, isian biasa tetap dipakai.
    if (!isian || maks === 0 || isian.maxLength !== maks || wadah.getAttribute("data-rs-kode") !== String(maks)) {
      return;
    }

    // Posisi kotak aktif: kotak berisi dipilih (ketikan menimpanya), atau kursor di kotak kosong pertama.
    function pilih(i) {
      var n = isian.value.length;
      var p = Math.max(0, Math.min(i, n, maks - 1));
      try {
        if (p < n) {
          isian.setSelectionRange(p, p + 1);
        } else {
          isian.setSelectionRange(p, p);
        }
      } catch (e) {
        // Beberapa peramban menolak setSelectionRange saat isian tidak terfokus; tampilan tetap disegarkan.
      }
      gambar();
    }

    function aktif() {
      var mulai = isian.selectionStart === null ? isian.value.length : isian.selectionStart;
      return Math.min(mulai, maks - 1);
    }

    function gambar() {
      var nilai = isian.value;
      var fokus = document.activeElement === isian;
      var a = aktif();
      for (var i = 0; i < maks; i++) {
        var c = nilai.charAt(i);
        sel[i].textContent = c;
        sel[i].classList.toggle("rs-kode__sel--isi", c !== "");
        sel[i].classList.toggle("rs-kode__sel--aktif", fokus && i === a);
      }
    }

    // Nilai selalu bersih (hanya angka 0-9, tanpa pemisah, paling banyak `maks`); posisi kursor dipertahankan.
    function rapikan() {
      var lama = isian.value;
      var akhir = isian.selectionEnd === null ? lama.length : isian.selectionEnd;
      var bersih = bersihkan(lama).slice(0, maks);
      var posisi = bersihkan(lama.slice(0, akhir)).length;
      if (bersih !== lama) {
        isian.value = bersih;
      }
      if (bersih !== "" || lama !== "") {
        lepasGalat();
      }
      pilih(posisi);
    }

    function lepasGalat() {
      if (wadah.classList.contains("rs-kode--galat")) {
        wadah.classList.remove("rs-kode--galat");
        isian.removeAttribute("aria-invalid");
      }
    }

    // Ketikan tanpa karakter sah (mis. tanda hubung) ditolak sebelum masuk, supaya tidak menimpa kotak yang dipilih.
    isian.addEventListener("beforeinput", function (event) {
      if (event.inputType === "insertText" && event.data !== null && bersihkan(event.data) === "") {
        event.preventDefault();
      }
    });
    isian.addEventListener("input", rapikan);
    // Sebagian pengisi otomatis hanya memicu change.
    isian.addEventListener("change", rapikan);

    isian.addEventListener("paste", function (event) {
      var data = event.clipboardData || window.clipboardData;
      if (!data) {
        return;
      }
      event.preventDefault();
      var tempel = bersihkan(data.getData("text"));
      if (tempel === "") {
        return;
      }
      var nilai = isian.value;
      var awal = isian.selectionStart === null ? nilai.length : isian.selectionStart;
      var akhir = isian.selectionEnd === null ? nilai.length : isian.selectionEnd;
      // Kode lengkap menggantikan seluruh isi; potongan disisipkan di kotak aktif.
      var baru = tempel.length >= maks ? tempel : nilai.slice(0, awal) + tempel + nilai.slice(akhir);
      isian.value = baru.slice(0, maks);
      lepasGalat();
      pilih(tempel.length >= maks ? maks : awal + tempel.length);
    });

    isian.addEventListener("keydown", function (event) {
      if (event.altKey || event.ctrlKey || event.metaKey) {
        return;
      }
      var a = aktif();
      var tujuan = null;
      if (event.key === "ArrowLeft") {
        tujuan = a - 1;
      } else if (event.key === "ArrowRight") {
        tujuan = a + 1;
      } else if (event.key === "Home" || event.key === "ArrowUp") {
        tujuan = 0;
      } else if (event.key === "End" || event.key === "ArrowDown") {
        tujuan = maks;
      }
      if (tujuan !== null) {
        event.preventDefault();
        pilih(tujuan);
      }
    });

    // Klik atau ketuk kotak: kotak itu yang aktif (bukan posisi piksel teks transparan).
    isian.addEventListener("click", function (event) {
      for (var i = 0; i < maks; i++) {
        var r = sel[i].getBoundingClientRect();
        if (event.clientX < r.right || i === maks - 1) {
          pilih(i);
          return;
        }
      }
    });

    isian.addEventListener("focus", function () {
      pilih(isian.value.length);
    });
    isian.addEventListener("blur", gambar);
    document.addEventListener("selectionchange", function () {
      if (document.activeElement === isian) {
        gambar();
      }
    });

    wadah.classList.add("rs-kode--aktif");
    if (isian.value !== "") {
      isian.value = bersihkan(isian.value).slice(0, maks);
    }
    if (document.activeElement === isian) {
      pilih(isian.value.length);
    } else {
      gambar();
    }
  }

  function mulai() {
    var semua = document.querySelectorAll("[data-rs-kode]");
    for (var i = 0; i < semua.length; i++) {
      pasang(semua[i]);
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mulai);
  } else {
    mulai();
  }
})();
