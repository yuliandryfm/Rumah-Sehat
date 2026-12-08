<#import "rs-icons.ftl" as icon>
<#-- Isian kode WhatsApp berkotak per karakter (permintaan owner Telegram 2026-12-08 06:10 UTC; usulan KEPUTUSAN di
     laporan task). Satu isian sungguhan `otp` (nama, nilai, dan batas sama dengan sebelumnya, kontrak provider tidak
     berubah) ditambah deretan kotak dekoratif aria-hidden. Tanpa JavaScript, kotak tidak tampil dan isian biasa
     dipakai (degradasi wajar). js/rsKodeKotak.js (berkas dari origin Keycloak, bukan skrip sebaris) menambahkan kelas
     rs-kode--aktif: isian menjadi lapisan transparan di atas kotak, sehingga tempel, isi otomatis one-time-code,
     backspace, dan papan ketik tetap milik satu isian itu.
     Jumlah kotak = properti tema rsKodePanjang (theme.properties), yang dijaga test statis
     web/scripts/keycloak-tema-korporat-kode.test.ts sama dengan panjang tetap provider (ChallengeMac.normalizeCode,
     ADR-032: 6 karakter A-Z0-9). Provider tidak mengirim panjang ke templat. -->
<#macro kotak galat=false terhubung=false>
<#local panjang = properties.rsKodePanjang?trim?number>
<div class="rs-isian rs-kode<#if galat> rs-kode--galat</#if>" data-rs-kode="${panjang?c}">
    <span class="rs-isian__ikon"><@icon.material name="lock" /></span>
    <input id="otp" name="otp" type="text" class="rs-input rs-kode__isian" autocomplete="one-time-code" inputmode="text" maxlength="${panjang?c}" autocapitalize="characters" autocorrect="off" spellcheck="false" required autofocus<#if galat> aria-invalid="true"</#if><#if terhubung> aria-describedby="kc-rs-wa-feedback"</#if>>
    <div class="rs-kode__kotak" aria-hidden="true"><#list 1..panjang as i><span class="rs-kode__sel"></span></#list></div>
</div>
</#macro>
