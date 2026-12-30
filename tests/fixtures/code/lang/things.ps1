<# help
#>
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Path, [int]$Count = 5)
function Get-Thing { Param($x) process { return $null } }
$items = Get-ChildItem -Path "$env:TEMP\$Path $(Get-Date -Format 'yyyy')" | Where-Object { $_.Length -gt 10kb -and $_.Name -like '*.txt' }
foreach ($item in $items) { Write-Host "It`n" -ForegroundColor Green } # done
@{ a = 1; b = [System.IO.Path]::Combine('a', 'b') }
