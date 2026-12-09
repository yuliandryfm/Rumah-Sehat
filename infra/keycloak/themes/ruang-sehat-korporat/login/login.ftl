<#import "template.ftl" as layout>
<#import "rs-icons.ftl" as icon>
<#import "passkeys.ftl" as passkeys>
<#-- Halaman masuk HR (Member Area), realm korporat (CR-044). Markup dan teks mengikuti desain user "korporat_login"
     (masuk_hr_member_area_ruang_sehat/code.html). Tanpa JavaScript buatan sendiri: kirim formulir oleh Keycloak,
     tampil/sembunyi kata sandi oleh modul passwordVisibility.js bawaan (atribut data-password-toggle), skrip demo
     "Memeriksa akses..." pada desain tidak dipakai.
     Dipertahankan dari login.ftl tema ruang-sehat (UP-73 opsi B, US-103 AC2, TD-16): semua kegagalan login memakai
     SATU blok galat #kc-login-error (role=alert) dengan struktur identik, tanpa galat per isian dan tanpa
     aria-invalid; keterkaitan galat dengan isian lewat aria-describedby. Id formulir/isian/tombol sama dengan
     bawaan Keycloak (kc-form-login, username, password, kc-login). -->
<@layout.registrationLayout displayMessage=false rsSplit=true; section>
<!-- template: login.ftl (ruang-sehat-korporat) -->
    <#if section = "header">
        ${msg("rsFormJudul")}
    <#elseif section = "rsIntro">
        <p class="rs-panel-form__bantuan">${msg("rsFormBantuan")}</p>
    <#elseif section = "rsBenefits">
        <ul class="rs-manfaat">
            <#-- Path ikon utuh (dengan penanda versi ?v=, web/scripts/keycloak-versi-aset.mjs) di daftar ini. -->
            <#list [["img/manfaat-katalog.svg?v=a068c0e57a", "rsManfaat1"], ["img/manfaat-peserta.svg?v=55beebe34b", "rsManfaat2"], ["img/manfaat-privasi.svg?v=4651a148c7", "rsManfaat3"]] as m>
            <li class="rs-manfaat__butir">
                <span class="rs-manfaat__ubin"><img src="${url.resourcesPath}/${m[0]}" alt="" width="20" height="20"></span>
                <span>${msg(m[1])}</span>
            </li>
            </#list>
        </ul>
    <#elseif section = "form">
        <#assign rsGagal = messagesPerField.existsError('username','password') || (message?has_content && message.type == 'error')>
        <#if realm.password>
            <form id="kc-form-login" class="rs-form" onsubmit="login.disabled = true; return true;" action="${url.loginAction}" method="post" novalidate="novalidate">
                <#if !usernameHidden??>
                    <div class="rs-kolom">
                        <label for="username" class="rs-label">${msg("rsLabelEmail")}</label>
                        <div class="rs-isian">
                            <span class="rs-isian__ikon"><@icon.material name="mail" /></span>
                            <input id="username" name="username" type="email" class="rs-input" autocomplete="${(enableWebAuthnConditionalUI?has_content)?then('username webauthn', 'username')}" required autofocus placeholder="${msg("rsPlaceholderEmail")}" value="${(login.username!'')}"<#if rsGagal> aria-describedby="kc-login-error"</#if>>
                        </div>
                    </div>
                </#if>
                <div class="rs-kolom">
                    <div class="rs-label-baris">
                        <label for="password" class="rs-label">${msg("rsLabelSandi")}</label>
                        <#if realm.resetPasswordAllowed>
                            <a id="kc-forgot-password" href="${url.loginResetCredentialsUrl}" class="rs-tautan-kecil">${msg("rsLupaSandi")}</a>
                        </#if>
                    </div>
                    <div class="rs-isian">
                        <span class="rs-isian__ikon"><@icon.material name="lock" /></span>
                        <input id="password" name="password" type="password" class="rs-input rs-input--sandi" autocomplete="current-password" required<#if usernameHidden??> autofocus</#if> placeholder="${msg("rsPlaceholderSandi")}"<#if rsGagal> aria-describedby="kc-login-error"</#if>>
                        <button type="button" id="password-show-password" class="rs-intip" aria-label="${msg("rsTampilkanSandi")}" aria-controls="password" aria-pressed="false" data-password-toggle
                                data-icon-show="rs-mata rs-mata--tampil" data-icon-hide="rs-mata rs-mata--sembunyi"
                                data-label-show="${msg("rsTampilkanSandi")}" data-label-hide="${msg("rsSembunyikanSandi")}"><span class="rs-mata rs-mata--tampil" aria-hidden="true"></span></button>
                    </div>
                </div>

                <#if realm.rememberMe && !usernameHidden??>
                    <div class="rs-ingat">
                        <label for="rememberMe" class="rs-ingat__label">
                            <input id="rememberMe" name="rememberMe" type="checkbox" class="rs-cek"<#if login.rememberMe??> checked</#if>>
                            <span>${msg("rsIngatPerangkat")}</span>
                        </label>
                    </div>
                </#if>

                <div id="kc-login-feedback">
                    <#if rsGagal>
                        <div id="kc-login-error" class="rs-umpan rs-umpan--galat" role="alert">
                            <p class="kc-feedback-text">${msg("rsLoginGagal")}</p>
                        </div>
                    <#elseif message?has_content>
                        <div id="kc-login-notice" class="rs-umpan rs-umpan--${message.type}" role="status">
                            <p class="kc-notice-text">${message.summary}</p>
                        </div>
                    </#if>
                </div>

                <input type="hidden" id="id-hidden-input" name="credentialId" <#if auth.selectedCredential?has_content>value="${auth.selectedCredential}"</#if>/>
                <div class="rs-aksi">
                    <button id="kc-login" name="login" type="submit" class="rs-tombol rs-tombol--utama">
                        <span>${msg("rsTombolMasuk")}</span>
                        <@icon.material name="arrow_forward" size=18 />
                    </button>
                </div>
            </form>
        </#if>
        <#-- A32-T15 P11 (ADR-032 butir 7.3 Pengajuan, rancangan K-07/K-20): tautan ke halaman publik /bantuan-akses web
             korporat = nilai theme.properties `rsBantuanAksesUrl` (dari env, bukan kode). Penjaga skema sama dengan
             `rsDaftarUrl` (https://, atau loopback lokal dengan host persis, TD-81). Kosong atau tidak diset = tanpa
             tautan: URL hanya diisi saat flag CORPORATE_RECOVERY_ENABLED hidup, jadi HR tidak diarahkan ke halaman yang
             belum melayani. Tab yang sama; `noreferrer` supaya URL alur login tidak terkirim sebagai Referer. -->
        <#assign rsBantuanAksesUrl = (properties.rsBantuanAksesUrl!'')?trim>
        <#if rsBantuanAksesUrl?starts_with("https://") || rsBantuanAksesUrl?matches("^http://(127\\.0\\.0\\.1|localhost)(:[0-9]+)?([/?#].*)?$")>
            <p id="kc-bantuan-akses-baris" class="rs-panel-form__bantuan">${msg("rsTidakDapatMasuk")} <a id="kc-bantuan-akses" href="${rsBantuanAksesUrl}" rel="noopener noreferrer" class="rs-tautan-kecil">${msg("rsAjukanPemulihan")}</a></p>
        </#if>
        <@passkeys.conditionalUIData />
    <#elseif section = "rsFooter">
        <#-- URL halaman daftar perusahaan web korporat = nilai theme.properties `rsDaftarUrl` (asal host dari konfigurasi, bukan kode). -->
        <#assign rsDaftarUrl = (properties.rsDaftarUrl!'')?trim>
        <div class="rs-kaki">
            <div class="rs-daftar">
                <div class="rs-daftar__teks">
                    <span class="rs-daftar__judul">${msg("rsBelumTerdaftar")}</span>
                    <span class="rs-daftar__isi">${msg("rsSiapkanDokumen")}</span>
                </div>
                <#-- Loopback harus host persis (TD-81): awalan saja menerima http://127.0.0.1.contoh.com atau http://localhost.contoh.com. -->
                <#if rsDaftarUrl?starts_with("https://") || rsDaftarUrl?matches("^http://(127\\.0\\.0\\.1|localhost)(:[0-9]+)?([/?#].*)?$")>
                    <a id="kc-daftar-perusahaan" href="${rsDaftarUrl}" target="_blank" rel="noopener noreferrer" class="rs-tombol rs-tombol--sekunder">${msg("rsDaftarkan")}</a>
                </#if>
            </div>
            <div class="rs-keamanan">
                <span class="rs-keamanan__ikon"><@icon.material name="shield_lock" size=18 /></span>
                <span>${msg("rsCatatanKeamanan")}</span>
            </div>
        </div>
    </#if>
</@layout.registrationLayout>
