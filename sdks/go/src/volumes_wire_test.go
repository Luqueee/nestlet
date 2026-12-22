package nestlet

import (
	"testing"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

func TestVolumeModeToWire(t *testing.T) {
	for mode, want := range map[VolumeCheckpointMode]wire.VolumeCheckpointMode{
		"":                         wire.VolumeCheckpointMode_VOLUME_CHECKPOINT_MODE_UNSPECIFIED,
		VolumeCheckpointModeShared: wire.VolumeCheckpointMode_VOLUME_CHECKPOINT_MODE_SHARED,
		VolumeCheckpointModeCopy:   wire.VolumeCheckpointMode_VOLUME_CHECKPOINT_MODE_COPY,
	} {
		got, err := volumeModeToWire(mode)
		if err != nil || got != want {
			t.Errorf("%q: got %v, %v", mode, got, err)
		}
	}
	if _, err := volumeModeToWire("both"); err == nil {
		t.Error("an unknown mode must be refused locally")
	}
}

func TestMountSpecCarriesOptions(t *testing.T) {
	mounts, err := addMount(nil, VolumeName("data"), "/data", &MountOptions{ReadOnly: true, GuestUID: 7})
	if err != nil {
		t.Fatal(err)
	}
	if o := mounts[0].options; !o.ReadOnly || o.GuestUID != 7 || o.GuestGID != 0 {
		t.Errorf("options not kept: %+v", o)
	}
}
