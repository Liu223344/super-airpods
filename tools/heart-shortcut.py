"""Generate an offline iPhone shortcut template. No access to heart history."""
from pathlib import Path
import plistlib
import uuid

actions = []

def uid():
    return str(uuid.uuid4()).upper()

def token(**value):
    return dict(WFSerializationType="WFTextTokenAttachment", Value=value)

def add(identifier, name="", **params):
    key = uid()
    actions.append(dict(WFWorkflowActionIdentifier="is.workflow.actions." + identifier,
                        WFWorkflowActionParameters=dict(UUID=key, **params)))
    return token(Type="ActionOutput", OutputUUID=key, OutputName=name)

def get(source, key):
    return add("getvalueforkey", "Dictionary Value", WFInput=source,
               WFDictionaryKey=key, WFGetDictionaryValueType="Value")

scan = add("scanbarcode", "QR/Barcode")
data = add("detect.dictionary", "Dictionary", WFInput=scan)
samples = get(data, "samples")
add("alert", WFAlertActionTitle="核对时间和心率后导入健康，仅扫描自己的离线码",
    WFAlertActionMessage=scan, WFAlertActionCancelButtonShown=True)
group = uid()
add("repeat.each", WFInput=samples, GroupingIdentifier=group, WFControlFlowMode=0)
item = token(Type="Variable", VariableName="Repeat Item")
timestamp = get(item, "date")
date = add("detect.date", "Dates", WFInput=timestamp)
bpm = get(item, "bpm")
quantity = dict(WFSerializationType="WFQuantityFieldValue",
                Value=dict(Unit="count/min", Magnitude=bpm))
add("health.quantity.log", WFQuantitySampleType="Heart Rate",
    WFQuantitySampleQuantity=quantity, WFQuantitySampleDate=date)
add("repeat.each", GroupingIdentifier=group, WFControlFlowMode=2)

shortcut = dict(WFWorkflowActions=actions, WFWorkflowTypes=[],
                WFWorkflowName="Super AirPods 心率",
                WFWorkflowMinimumClientVersion=900,
                WFWorkflowIcon=dict(WFWorkflowIconStartColor=4282601983,
                                    WFWorkflowIconGlyphNumber=59511))
Path("Heart.unsigned.shortcut").write_bytes(plistlib.dumps(shortcut, fmt=plistlib.FMT_BINARY))
