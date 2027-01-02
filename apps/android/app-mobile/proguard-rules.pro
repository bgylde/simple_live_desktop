# JNA & UniFFI bindings
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { *; }
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod
-keep class uniffi.simple_live_ffi.** { *; }
-keepclassmembers class uniffi.simple_live_ffi.** { *; }

# Keep AndroidX / Media3 / OkHttp / Coil / ZXing optional dependency warnings clean
-dontwarn com.sun.jna.**
-dontwarn java.awt.**
-dontwarn javax.annotation.**
-dontwarn okhttp3.**
-dontwarn okio.**
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**
-dontwarn org.checkerframework.**
-dontwarn com.google.errorprone.**
-dontwarn kotlin.annotations.**
-dontwarn android.window.**

# Keep ZXing barcode scanner classes referenced from layouts/intents
-keep class com.journeyapps.barcodescanner.** { *; }
-keep class com.google.zxing.** { *; }

# Keep app entrypoints & Media3 callbacks
-keepclassmembers class * extends androidx.lifecycle.ViewModel {
    <init>(...);
}
-keepclassmembers class * extends android.app.Service {
    <init>();
}
-keepclassmembers class * extends android.app.job.JobService {
    <init>();
}
