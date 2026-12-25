# Rust finds this class by its name; Tauri finds the commands and callbacks by their annotations.
-keep public class tw.swiftprint.device.DevicePlugin {
  public <init>(...);
  @app.tauri.annotation.* <methods>;
}
-keep public class tw.swiftprint.device.WatchArgs { *; }
-keepattributes RuntimeVisibleAnnotations,AnnotationDefault
