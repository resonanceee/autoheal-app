# Camera faults (category "camera"). Contract: lab/macos/lab.sh. Only the browser site permissions can be made on a
# daily Mac: app permissions (TCC) are the user's, and a missing or unrecognized camera needs unplugging by hand. The
# faults use a lab browser profile (catlib.sh lab_profile), never the user's own browsers; nothing needs root.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_camera() {
  printf 'site_camera_blocked\tLab browser profile (Vivaldi folder) blocks the camera for Google Meet\n'
  printf 'camera_all_sites_blocked\tLab browser profile (Vivaldi folder) blocks the camera for every website\n'
}

inject_site_camera_blocked() { lab_profile media_stream_camera site; }
restore_site_camera_blocked() { lab_profile_remove; }

inject_camera_all_sites_blocked() { lab_profile media_stream_camera all; }
restore_camera_all_sites_blocked() { lab_profile_remove; }

check_camera() { lab_profile_check; }
