# JNA & UniFFI bindings
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { *; }
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod
-keep class uniffi.simple_live_ffi.** { *; }
-keepclassmembers class uniffi.simple_live_ffi.** { *; }

# Optional dependency warnings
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
