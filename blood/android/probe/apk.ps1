# Packs build.ps1's library and Blood's BloodView into a signed debug APK, without Gradle (Windows).
# Needs ANDROID_HOME (build-tools 36.0.0, platform 36), JAVA_HOME and ANDROID_NDK_HOME.
# Usage: pwsh -NoProfile -File blood\android\probe\apk.ps1 -Lib <libapp.so> -Out <apk> [-Blood <blood sources>]
# The probe connects to the address or pairing link in files/address:
#   'http://...' | adb shell "run-as dev.blood.codenomad sh -c 'mkdir -p files; cat > files/address'"
param([Parameter(Mandatory)][string]$Lib, [Parameter(Mandatory)][string]$Out, [string]$Blood = 'R:\cn-blood\blood-src')
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$id = 'dev.blood.codenomad'
$bt = "$env:ANDROID_HOME\build-tools\36.0.0"; $jar = "$env:ANDROID_HOME\platforms\android-36\android.jar"
$w = Join-Path ([IO.Path]::GetTempPath()) "cn-apk-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory "$w\classes", "$w\dex", "$w\lib\arm64-v8a" | Out-Null
@"
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="$id">
  <uses-sdk android:minSdkVersion="28" android:targetSdkVersion="34"/>
  <uses-permission android:name="android.permission.INTERNET"/>
  <application android:label="CodeNomad Blood" android:debuggable="true" android:extractNativeLibs="true">
    <activity android:name=".Main" android:exported="true" android:windowSoftInputMode="adjustResize"
        android:theme="@android:style/Theme.Material.NoActionBar"
        android:configChanges="orientation|screenSize|smallestScreenSize|screenLayout|keyboard|keyboardHidden|uiMode|density">
      <intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter>
    </activity>
  </application>
</manifest>
"@ | Set-Content "$w\AndroidManifest.xml"
@"
package $id;
public final class Main extends android.app.Activity {
    @Override protected void onCreate(android.os.Bundle state) {
        super.onCreate(state);
        System.loadLibrary("app");
        org.bloodlang.ui.BloodView view = new org.bloodlang.ui.BloodView(this);
        view.setId(1);
        setContentView(view);
        view.requestFocus();
    }
}
"@ | Set-Content "$w\Main.java"
& "$env:JAVA_HOME\bin\javac.exe" -nowarn -d "$w\classes" -classpath $jar "$w\Main.java" (Get-ChildItem "$Blood\pkg\ui\android\java\org\bloodlang\ui\*.java").FullName
& "$bt\d8.bat" --min-api 28 --lib $jar --output "$w\dex" (Get-ChildItem "$w\classes" -Recurse -Filter *.class).FullName
& "$bt\aapt2.exe" link -o "$w\base.apk" --manifest "$w\AndroidManifest.xml" -I $jar
Copy-Item $Lib "$w\lib\arm64-v8a\libapp.so"
& "$env:ANDROID_NDK_HOME\toolchains\llvm\prebuilt\windows-x86_64\bin\llvm-strip.exe" "$w\lib\arm64-v8a\libapp.so"
Copy-Item "$w\dex\classes.dex" $w
Push-Location $w; & "$env:JAVA_HOME\bin\jar.exe" uf base.apk classes.dex lib/arm64-v8a/libapp.so; Pop-Location
& "$bt\zipalign.exe" -f -P 16 4 "$w\base.apk" "$w\aligned.apk"
& "$env:JAVA_HOME\bin\keytool.exe" -genkeypair -keystore "$w\debug.keystore" -storepass android -keypass android -alias debug -keyalg RSA -validity 30 -dname CN=blood-probe | Out-Null
& "$bt\apksigner.bat" sign --ks "$w\debug.keystore" --ks-pass pass:android --out $Out "$w\aligned.apk"
Remove-Item -Recurse -Force $w
"{0} {1:n1} MB" -f $Out, ((Get-Item $Out).Length / 1MB)
