package model

// SystemDiskRef names a system disk: a *SystemDisk, or a DiskID.
type SystemDiskRef interface {
	systemDiskID() string
}

// DiskID is a system disk referred to by its id.
type DiskID string

func (d DiskID) systemDiskID() string { return string(d) }

func (d *SystemDisk) systemDiskID() string { return d.ID }

// SystemDiskID is the id ref selects.
func SystemDiskID(ref SystemDiskRef) string { return ref.systemDiskID() }
