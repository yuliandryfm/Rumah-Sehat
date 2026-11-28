// Menjaga aria-pressed tombol tampil/sembunyi kata sandi sinkron dengan jenis isian (CR-044; desain code.html baris 256 dan 327).
// Modul bawaan Keycloak passwordVisibility.js hanya menukar aria-label dan ikon. Berkas ini disajikan dari origin Keycloak
// (bukan skrip sebaris), jadi aman terhadap CSP; membaca keadaan setelah klik, bukan menebak urutan penangan.
document.addEventListener("click", (event) => {
  const tombol = event.target instanceof Element ? event.target.closest("[data-password-toggle]") : null;
  if (!tombol) {
    return;
  }
  const isian = document.getElementById(tombol.getAttribute("aria-controls"));
  if (isian) {
    tombol.setAttribute("aria-pressed", isian.type === "text" ? "true" : "false");
  }
});
