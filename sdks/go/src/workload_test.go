package nestlet

import (
	"context"
	"testing"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

type workloadClient struct {
	wire.MachinesServiceClient
	create *wire.CreateMachineRequest
	starts []*wire.StartMachineWorkloadRequest
}

func (c *workloadClient) CreateMachine(_ context.Context, req *wire.CreateMachineRequest, _ ...grpc.CallOption) (*wire.Machine, error) {
	c.create = req
	return &wire.Machine{MachineId: "machine", State: wire.MachineState_MACHINE_STATE_RUNNING}, nil
}

func (c *workloadClient) ListMachines(_ context.Context, _ *wire.ListMachinesRequest, _ ...grpc.CallOption) (*wire.ListMachinesResponse, error) {
	return &wire.ListMachinesResponse{Machines: []*wire.Machine{{MachineId: "machine", State: wire.MachineState_MACHINE_STATE_RUNNING}}}, nil
}

func (c *workloadClient) StartMachineWorkload(_ context.Context, req *wire.StartMachineWorkloadRequest, _ ...grpc.CallOption) (*wire.Machine, error) {
	c.starts = append(c.starts, req)
	if len(c.starts) == 1 {
		return nil, status.Error(codes.Unavailable, "lost reply")
	}
	return &wire.Machine{MachineId: req.MachineId, Workload: &wire.WorkloadStatus{State: wire.WorkloadState_WORKLOAD_STATE_RUNNING}}, nil
}

func TestLeaseWorkloadUsesGeneratedRequestAndReplays(t *testing.T) {
	w := &workloadClient{}
	c := &Client{wire: w, machines: make(map[*Machine]struct{}), owners: context.Background()}
	options := &wire.CreateMachineRequest{Image: &wire.ImageRef{Reference: "http"}, OwnershipMode: wire.OwnershipMode_OWNERSHIP_MODE_LEASE}
	machine, err := c.CreateMachine(context.Background(), options)
	if err != nil {
		t.Fatal(err)
	}
	defer machine.Abandon()
	listed, err := c.ListMachines(context.Background())
	if err != nil || len(listed) != 1 || listed[0].ID != machine.ID() {
		t.Fatalf("list machines: %v, %v", listed, err)
	}
	if machine.stopOwner != nil || w.create.GetImage().GetReference() != "http" || w.create.GetRequestId() == "" || options.GetRequestId() != "" {
		t.Fatal("lease creation changed the request or started an owner stream")
	}
	request := &wire.StartMachineWorkloadRequest{ImageDefault: true}
	reply, err := machine.StartWorkload(context.Background(), request)
	if err != nil {
		t.Fatal(err)
	}
	if reply.GetWorkload().GetState() != wire.WorkloadState_WORKLOAD_STATE_RUNNING || len(w.starts) != 2 || w.starts[0].GetRequestId() == "" || w.starts[0].GetRequestId() != w.starts[1].GetRequestId() || w.starts[0].GetMachineId() != machine.ID() || request.GetMachineId() != "" || request.GetRequestId() != "" {
		t.Fatal("workload replay changed identity, lost status, or mutated the caller's request")
	}
}

func TestDetachedMachineIsNeitherKeptAliveNorTracked(t *testing.T) {
	w := &workloadClient{}
	c := &Client{wire: w, machines: make(map[*Machine]struct{}), owners: context.Background()}
	machine, err := c.CreateMachine(context.Background(), &wire.CreateMachineRequest{Image: &wire.ImageRef{Reference: "http"}, OwnershipMode: wire.OwnershipMode_OWNERSHIP_MODE_DETACHED})
	if err != nil {
		t.Fatal(err)
	}
	if w.create.GetOwnershipMode() != wire.OwnershipMode_OWNERSHIP_MODE_DETACHED || machine.stopOwner != nil || len(c.machines) != 0 {
		t.Fatal("a detached machine must send its mode, open no owner stream and stay out of the set Close destroys")
	}
	machine.Abandon()
}
